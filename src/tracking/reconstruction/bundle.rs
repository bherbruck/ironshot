//! Joint bundle adjustment with analytic Jacobians. Eliminate independent
//! 3x3 point blocks before solving for camera updates. The dense matrix
//! dimension depends only on the number of keyframes.

use super::{
    Input, Model, ReconstructionError,
    algebra::{cholesky, forward, outer, solve},
};
use glam::{DMat3, DQuat, DVec3};

struct Block {
    track: usize,
    inverse: DMat3,
    rhs: DVec3,
    cross: Vec<(usize, DVec3)>,
}

struct System {
    a: Vec<f64>,
    b: Vec<f64>,
    blocks: Vec<Block>,
}

struct Bundle<'a> {
    data: &'a Input,
    anchored: bool,
    mask: Vec<Vec<bool>>,
    robust: bool,
}

impl Bundle<'_> {
    fn cost(&self, model: &Model) -> f64 {
        let mut loss = 0.;
        let radius2 = self.data.tolerance.powi(2);
        for (k, &point) in model.points.iter().enumerate() {
            let Some(x) = point else { continue };
            for (i, &obs) in self.data.obs[k].iter().enumerate() {
                let Some(obs) = obs else { continue };
                if !self.mask[k][i] {
                    continue;
                }
                let Some(p) = model.project(i, x) else {
                    return f64::INFINITY;
                };
                let error = p.distance_squared(obs);
                loss += if self.robust {
                    radius2 * (error / radius2).ln_1p()
                } else {
                    error
                };
            }
        }
        loss
    }

    fn select(&mut self, model: &Model) {
        for (k, &point) in model.points.iter().enumerate() {
            let Some(x) = point else { continue };
            for (i, &obs) in self.data.obs[k].iter().enumerate() {
                let Some(obs) = obs else { continue };
                self.mask[k][i] = model
                    .project(i, x)
                    .is_some_and(|p| self.robust || p.distance(obs) <= self.data.tolerance);
            }
            if self.mask[k].iter().filter(|&&m| m).count() < 2
                && !(self.anchored && self.data.anchors[k].is_some())
            {
                self.mask[k].fill(false);
            }
        }
    }

    fn linearize(&self, model: &Model, lambda: f64) -> Option<System> {
        let lens = model.intrinsics;
        let shared = self.data.fit.parameters();
        let offset = self.data.views * 6;
        let n = offset + shared;
        let mut a = vec![0.; n * n];
        let mut b = vec![0.; n];
        let mut blocks = Vec::new();
        let scale2 = self.data.tolerance.powi(2);
        for (k, &point) in model.points.iter().enumerate() {
            let Some(point) = point else { continue };
            let movable = !self.anchored || self.data.anchors[k].is_none();
            let mut h = DMat3::ZERO;
            let mut g = DVec3::ZERO;
            let mut cross = Vec::new();
            let mut lens_cross = [DVec3::ZERO; 4];
            for (i, &uv) in self.data.obs[k].iter().enumerate() {
                let Some(uv) = uv else { continue };
                if !self.mask[k][i] {
                    continue;
                }
                let camera = self.anchored || i != model.seed[0];
                let pose = model.poses[i]?;
                let q = pose.local(point);
                let p = q.truncate() / q.z;
                let (prediction, jacobian, lens_columns) = lens.derivatives(p)?;
                let r = uv - prediction;
                let weight = if self.robust {
                    1. / (1. + r.length_squared() / scale2)
                } else {
                    1.
                };
                let mut coupling = [DVec3::ZERO; 6];
                let base = 6 * i;
                for axis in 0..2 {
                    let residual = r[axis];
                    let grad = jacobian.row(axis);
                    let v = grad.extend(-grad.dot(p)) / q.z;
                    let w = q.cross(v);
                    let row = [
                        v.x,
                        v.y,
                        v.z,
                        w.x,
                        w.y,
                        w.z,
                        lens_columns[0][axis],
                        lens_columns[1][axis],
                        lens_columns[2][axis],
                        lens_columns[3][axis],
                    ];
                    let index = |u: usize| if u < 6 { base + u } else { offset + u - 6 };
                    let active = (if camera { 0 } else { 6 })..6 + shared;
                    let j = pose.rotation.conjugate() * v;
                    if movable {
                        h += outer(j, j) * weight;
                        g += j * (weight * residual);
                    }
                    for u in active.clone() {
                        let factor = weight * row[u];
                        b[index(u)] += factor * residual;
                        for v in active.clone() {
                            a[index(u) * n + index(v)] += factor * row[v];
                        }
                        if movable && u < 6 {
                            coupling[u] += j * factor;
                        } else if movable {
                            lens_cross[u - 6] += j * factor;
                        }
                    }
                }
                if movable && camera {
                    cross.extend(coupling.into_iter().enumerate().map(|(j, c)| (base + j, c)));
                }
            }
            if movable && self.mask[k].iter().any(|&active| active) {
                cross.extend(
                    lens_cross
                        .into_iter()
                        .take(shared)
                        .enumerate()
                        .map(|(j, c)| (offset + j, c)),
                );
            }
            if movable && !cross.is_empty() {
                let diag = DVec3::new(h.x_axis.x, h.y_axis.y, h.z_axis.z).max(DVec3::splat(1e-16));
                h += DMat3::from_diagonal(lambda * diag);
                if h.determinant() <= 0. {
                    return None;
                }
                blocks.push(Block {
                    track: k,
                    inverse: h.inverse(),
                    rhs: g,
                    cross,
                });
            }
        }
        for i in 0..n {
            a[i * n + i] += lambda * a[i * n + i].max(1e-16);
        }
        // S = A - B H^-1 B^T. Cross blocks exist only for observations
        // of a single common landmark, so missing data needs no padding.
        for block in &blocks {
            for &(i, left) in &block.cross {
                let row = block.inverse * left;
                b[i] -= row.dot(block.rhs);
                for &(j, right) in &block.cross {
                    a[i * n + j] -= row.dot(right);
                }
            }
        }
        Some(System { a, b, blocks })
    }

    fn step(&self, model: &Model, lambda: f64) -> Option<Model> {
        let System {
            mut a,
            mut b,
            blocks,
        } = self.linearize(model, lambda)?;
        if !solve(&mut a, &mut b) {
            return None;
        }
        let mut next = model.clone();
        let shared = &b[self.data.views * 6..];
        if let Some(&log_gain) = shared.first() {
            next.intrinsics.gain *= log_gain.exp();
            next.intrinsics.k1 += shared.get(1).copied().unwrap_or_default();
            if let [_, _, dp1, dp2] = shared {
                next.intrinsics.p1 += dp1;
                next.intrinsics.p2 += dp2;
            }
            if !next.intrinsics.valid(self.data) {
                return None;
            }
        }
        for (pose, d) in next.poses.iter_mut().zip(b.as_chunks::<6>().0) {
            let pose = pose.as_mut()?;
            let [x, y, z, rx, ry, rz] = *d;
            let rotation = DQuat::from_scaled_axis(DVec3::new(rx, ry, rz));
            pose.rotation = (rotation * pose.rotation).normalize();
            pose.offset = rotation * pose.offset + DVec3::new(x, y, z);
        }
        for block in blocks {
            let mut rhs = block.rhs;
            for (i, row) in block.cross {
                rhs -= row * b[i];
            }
            *next.points[block.track].as_mut()? += block.inverse * rhs;
        }
        if !self.anchored {
            // The first seed camera is fixed. Uniform rescaling removes
            // the remaining gauge direction without altering projections.
            let scale = next.poses[model.seed[1]]?.offset.length().recip();
            if !scale.is_finite() {
                return None;
            }
            for pose in next.poses.iter_mut().flatten() {
                pose.offset *= scale;
            }
            for point in next.points.iter_mut().flatten() {
                *point *= scale;
            }
        }
        Some(next)
    }
}

pub(super) fn optimize(
    data: &Input,
    model: &mut Model,
    anchored: bool,
) -> Result<usize, ReconstructionError> {
    let mut problem = Bundle {
        data,
        anchored,
        mask: vec![vec![false; data.views]; data.obs.len()],
        robust: true,
    };
    let mut updates = 0;
    let trim = data.lens.iterations / 3;
    for (robust, budget) in [(true, data.lens.iterations - trim), (false, trim)] {
        problem.robust = robust;
        problem.select(model);
        let mut cost = problem.cost(model);
        if !cost.is_finite() {
            return Err(ReconstructionError::Singular);
        }
        let mut damping = 1e-3;
        for _ in 0..budget {
            let Some(next) = problem.step(model, damping) else {
                damping *= 10.;
                continue;
            };
            let trial = problem.cost(&next);
            if trial < cost {
                *model = next;
                updates += 1;
                if cost - trial <= cost * 1e-10 {
                    break;
                }
                cost = trial;
                damping = (damping * 0.3).max(1e-10);
            } else {
                damping *= 10.;
                if damping > 1e6 {
                    break;
                }
            }
        }
    }
    Ok(updates)
}

/// Marginal standard errors from the undamped joint normal equations.
/// Point coordinates have been eliminated exactly. Solve against each
/// shared unit vector to marginalize pose uncertainty as well.
pub(super) fn uncertainty(
    model: &Model,
    data: &Input,
    mask: &[Vec<bool>],
    error: f64,
) -> Option<[f64; 4]> {
    let anchored = data.anchors.iter().any(Option::is_some);
    let problem = Bundle {
        data,
        anchored,
        mask: mask.to_vec(),
        robust: false,
    };
    let System {
        mut a,
        mut b,
        blocks,
    } = problem.linearize(model, 0.)?;
    let n = b.len();
    let mut unknowns = n + blocks.len() * 3;
    if !anchored {
        // The first seed is fixed in the Jacobian. Constrain only the
        // length of the baseline to remove the remaining scale null mode.
        for i in model.seed[0] * 6..model.seed[0] * 6 + 6 {
            a[i * n + i] = 1.;
        }
        let base = model.seed[1] * 6;
        let axis = model.poses[model.seed[1]]?.offset.normalize();
        for i in 0..3 {
            for j in 0..3 {
                a[(base + i) * n + base + j] += axis[i] * axis[j];
            }
        }
        unknowns -= 7;
    }
    let observed = mask.iter().flatten().filter(|&&used| used).count() * 2;
    if observed <= unknowns {
        return None;
    }
    // Perfect synthetic correspondences still need an observability test.
    let variance = (error / (observed - unknowns) as f64).max((0.25 / data.focal).powi(2));
    // Factor once for all four coefficients. For A = L L^T, the ith
    // diagonal entry of A^-1 equals the squared norm of L^-1 e_i. Only
    // the trailing lens block of that triangular system is nonzero.
    if !cholesky(&mut a, n) {
        return None;
    }
    let mut sigma = [0.; 4];
    for (j, s) in sigma.iter_mut().enumerate().take(data.fit.parameters()) {
        let i = data.views * 6 + j;
        b[i..].fill(0.);
        b[i] = 1.;
        forward(&a, &mut b, i);
        let marginal = b[i..].iter().map(|x| x * x).sum::<f64>();
        if !marginal.is_finite() || marginal <= 0. {
            return None;
        }
        *s = (variance * marginal).sqrt();
    }
    Some(sigma)
}

//! Joint bundle adjustment with analytic Jacobians. Eliminate independent
//! 3x3 point blocks before solving for camera updates. The dense matrix
//! dimension depends only on the number of keyframes.

use super::{
    Input, Model, ReconstructionError,
    algebra::{outer, solve},
};
use glam::{DMat3, DQuat, DVec3};

struct Block {
    track: usize,
    inverse: DMat3,
    rhs: DVec3,
    cross: Vec<(usize, [DVec3; 6])>,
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
                let Some(p) = model.poses[i].unwrap().project(x) else {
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
                self.mask[k][i] = model.poses[i]
                    .unwrap()
                    .project(x)
                    .is_some_and(|p| self.robust || p.distance(obs) <= self.data.tolerance);
            }
            if self.mask[k].iter().filter(|&&m| m).count() < 2
                && !(self.anchored && self.data.anchors[k].is_some())
            {
                self.mask[k].fill(false);
            }
        }
    }

    fn step(&self, model: &Model, lambda: f64) -> Option<Model> {
        let n = self.data.views * 6;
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
            for (i, &uv) in self.data.obs[k].iter().enumerate() {
                let Some(uv) = uv else { continue };
                if !self.mask[k][i] {
                    continue;
                }
                let camera = self.anchored || i != model.seed[0];
                let pose = model.poses[i]?;
                let q = pose.local(point);
                let p = q.truncate() / q.z;
                let r = uv - p;
                let weight = if self.robust {
                    1. / (1. + r.length_squared() / scale2)
                } else {
                    1.
                };
                let mut coupling = [DVec3::ZERO; 6];
                let base = 6 * i;
                for (direction, residual) in [
                    (DVec3::new(1., 0., -p.x), r.x),
                    (DVec3::new(0., 1., -p.y), r.y),
                ] {
                    let v = direction / q.z;
                    let w = q.cross(v);
                    let row = [v.x, v.y, v.z, w.x, w.y, w.z];
                    let j = pose.rotation.conjugate() * v;
                    if movable {
                        h += outer(j, j) * weight;
                        g += j * (weight * residual);
                    }
                    if camera {
                        for u in 0..6 {
                            let factor = weight * row[u];
                            b[base + u] += factor * residual;
                            for v in 0..6 {
                                a[(base + u) * n + base + v] += factor * row[v];
                            }
                            if movable {
                                coupling[u] += j * factor;
                            }
                        }
                    }
                }
                if movable && camera {
                    cross.push((base, coupling));
                }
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
            for &(i, ref left) in &block.cross {
                for u in 0..6 {
                    let row = block.inverse * left[u];
                    b[i + u] -= row.dot(block.rhs);
                    for &(j, ref right) in &block.cross {
                        for v in 0..6 {
                            a[(i + u) * n + j + v] -= row.dot(right[v]);
                        }
                    }
                }
            }
        }
        if !solve(&mut a, &mut b) {
            return None;
        }
        let mut next = model.clone();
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
                for u in 0..6 {
                    rhs -= row[u] * b[i + u];
                }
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

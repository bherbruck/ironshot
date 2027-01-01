//! Triangulation, camera registration and similarity alignment.

use super::{
    Input, Model, Pose, ReconstructionError,
    algebra::{Normal, Samples, bases, outer},
};
use crate::tracking::{Pin, solve};
use glam::{DMat3, DQuat, DVec2, DVec3};

/// Midpoint of closest approach, with a positive range on both rays.
pub(super) fn intersect(a: Pose, u: DVec2, b: Pose, v: DVec2, min_sine: f64) -> Option<DVec3> {
    let left = a.ray(u);
    let right = b.ray(v);
    let shift = b.center() - a.center();
    let c = left.dot(right);
    let determinant = 1. - c * c;
    if determinant < min_sine * min_sine {
        return None;
    }
    let x = shift.dot(left);
    let y = shift.dot(right);
    let l = (x - c * y) / determinant;
    let r = (c * x - y) / determinant;
    if l <= 0. || r <= 0. {
        return None;
    }
    Some((a.center() + left * l + b.center() + right * r) * 0.5)
}

pub(super) fn spans_plane(points: &[DVec3]) -> bool {
    if points.len() < 3 {
        return false;
    }
    let a = points[0];
    let Some(b) = points
        .iter()
        .map(|p| *p - a)
        .max_by(|u, v| u.length_squared().total_cmp(&v.length_squared()))
    else {
        return false;
    };
    points
        .iter()
        .any(|p| b.cross(*p - a).length() > b.length_squared() * 1e-4)
}

fn triangulate(samples: &[(Pose, DVec2)], data: &Input) -> Option<DVec3> {
    if samples.len() < 2 {
        return None;
    }
    let cap = (data.tolerance * 2.5).powi(2);
    let mut best = (usize::MAX, f64::INFINITY, None);
    let mut attempt = |i: usize, j: usize| {
        let (a, u) = samples[i];
        let (b, v) = samples[j];
        let Some(p) = intersect(a, u, b, v, data.min_sine) else {
            return;
        };
        let mut loss = 0.;
        let mut missed = 0;
        for &(pose, obs) in samples {
            let error = pose
                .project(p)
                .map_or(cap, |q| q.distance_squared(obs).min(cap));
            missed += usize::from(error >= cap);
            loss += error;
        }
        if missed + 2 <= samples.len() && (missed, loss) < (best.0, best.1) {
            best = (missed, loss, Some(p));
        }
    };
    if samples.len() <= 12 {
        for i in 0..samples.len() {
            for j in i + 1..samples.len() {
                attempt(i, j);
            }
        }
    } else {
        let mut rng = Samples(0x8ff03511);
        attempt(0, samples.len() - 1);
        for _ in 0..64 {
            let [i, j] = rng.draw(samples.len());
            attempt(i, j);
        }
    }
    best.2
}

type Match = (DVec3, DVec2);

/// Calibrated direct linear resection with a centred 3D design matrix.
fn resect(matches: &[Match]) -> Option<Pose> {
    let center = matches.iter().map(|&(p, _)| p).sum::<DVec3>() / matches.len() as f64;
    let variance = matches
        .iter()
        .map(|&(p, _)| p.distance_squared(center))
        .sum::<f64>()
        / matches.len() as f64;
    let scale = (3. / variance).sqrt();
    if !scale.is_finite() {
        return None;
    }
    let mut n = Normal::default();
    for &(p, uv) in matches {
        let [x, y, z] = ((p - center) * scale).to_array();
        let [u, v] = uv.to_array();
        n.add([x, y, z, 1., 0., 0., 0., 0., -u * x, -u * y, -u * z, -u]);
        n.add([0., 0., 0., 0., x, y, z, 1., -v * x, -v * y, -v * z, -v]);
    }
    let a = n.null()?;
    let cols = |i: usize| DVec3::new(a[i], a[i + 4], a[i + 8]);
    let m = DMat3::from_cols(cols(0), cols(1), cols(2));
    let sign = m.determinant().signum();
    let (u, v, ratio) = bases(m * sign)?;
    if ratio < 0.55 {
        return None;
    }
    let rotation = DQuat::from_mat3(&(u * v.transpose())).normalize();
    let gain = (0..3).map(|i| m.col(i).length()).sum::<f64>() * scale / 3.;
    let offset = cols(3) * (sign / gain) - rotation * center;
    offset.is_finite().then_some(Pose { rotation, offset })
}

fn refine(pose: Pose, matches: &[Match], data: &Input) -> Option<Pose> {
    let pins: Vec<_> = matches
        .iter()
        .filter(|&&(p, _)| pose.local(p).z > 0.)
        .map(|&(point, p)| Pin {
            point: point.as_vec3(),
            uv: ((p * data.focal + data.center) / (data.center * 2.)).as_vec2(),
        })
        .collect();
    let result = solve(pose.camera(data.lens.fov_y), data.lens.size, &pins)?;
    let c = result.camera;
    let z = c.forward().as_dvec3().normalize();
    let x = z.cross(c.up.as_dvec3()).normalize();
    let rotation = DQuat::from_mat3(&DMat3::from_cols(x, z.cross(x), z))
        .conjugate()
        .normalize();
    Some(Pose {
        rotation,
        offset: rotation * (-c.eye.as_dvec3()),
    })
}

fn register(matches: &[Match], neighbor: Pose, data: &Input) -> Option<Pose> {
    if matches.len() < 6 {
        return None;
    }
    let cap = (data.tolerance * 3.).powi(2);
    let score = |pose: Pose| -> f64 {
        matches
            .iter()
            .map(|&(p, uv)| {
                pose.project(p)
                    .map_or(cap, |q| q.distance_squared(uv).min(cap))
            })
            .sum()
    };
    let mut best = neighbor;
    let mut loss = score(neighbor);
    let mut rng = Samples(0x716ab991);
    for i in 0..=data.lens.trials.min(240) {
        let hypothesis = if i == 0 {
            resect(matches)
        } else {
            let subset = rng.draw::<6>(matches.len()).map(|k| matches[k]);
            resect(&subset)
        };
        if let Some(pose) = hypothesis {
            let cost = score(pose);
            if cost < loss {
                best = pose;
                loss = cost;
            }
        }
        if loss < 0.01 * matches.len() as f64 * cap || matches.len() == 6 {
            break;
        }
    }
    for initial in [best, neighbor] {
        if let Some(candidate) = refine(initial, matches, data) {
            let cost = score(candidate);
            if cost < loss {
                best = candidate;
                loss = cost;
            }
        }
    }
    let inliers = matches
        .iter()
        .filter(|&&(p, uv)| {
            best.project(p)
                .is_some_and(|q| q.distance_squared(uv) < cap)
        })
        .count();
    (inliers >= 6 && inliers * 3 >= matches.len()).then_some(best)
}

impl Model {
    pub(super) fn triangulate(&mut self, data: &Input) {
        let mut samples = Vec::new();
        for (point, track) in self.points.iter_mut().zip(&data.obs) {
            samples.clear();
            for (pose, obs) in self.poses.iter().zip(track) {
                if let (Some(p), Some(uv)) = (*pose, *obs) {
                    samples.push((p, uv));
                }
            }
            *point = triangulate(&samples, data);
        }
    }

    pub(super) fn register(&mut self, data: &Input) -> Result<(), ReconstructionError> {
        for _ in 2..data.views {
            let mut order = Vec::new();
            for (i, p) in self.poses.iter().enumerate() {
                if p.is_some() {
                    continue;
                }
                let count = self
                    .points
                    .iter()
                    .zip(&data.obs)
                    .filter(|(x, track)| x.is_some() && track[i].is_some())
                    .count();
                order.push((count, i));
            }
            order.sort_by_key(|a| std::cmp::Reverse(a.0));
            let mut found = false;
            for &(_, i) in &order {
                let matches: Vec<_> = self
                    .points
                    .iter()
                    .zip(&data.obs)
                    .filter_map(|(&p, obs)| Some((p?, obs[i]?)))
                    .collect();
                let neighbor = self
                    .poses
                    .iter()
                    .enumerate()
                    .filter_map(|(j, &pose)| Some((i.abs_diff(j), pose?)))
                    .min_by_key(|p| p.0)
                    .unwrap()
                    .1;
                if let Some(next) = register(&matches, neighbor, data) {
                    self.poses[i] = Some(next);
                    self.triangulate(data);
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(ReconstructionError::View(order[0].1));
            }
        }
        Ok(())
    }

    fn similarity(&mut self, q: DQuat, scale: f64, translation: DVec3) {
        for x in self.points.iter_mut().flatten() {
            *x = q * *x * scale + translation;
        }
        for pose in self.poses.iter_mut().flatten() {
            pose.rotation = (pose.rotation * q.conjugate()).normalize();
            pose.offset = pose.offset * scale - pose.rotation * translation;
        }
    }

    pub(super) fn y_up(&mut self) {
        self.similarity(DQuat::from_xyzw(1., 0., 0., 0.), 1., DVec3::ZERO);
    }

    pub(super) fn align(&mut self, data: &Input) -> Result<(), ReconstructionError> {
        let pairs: Vec<_> = self
            .points
            .iter()
            .zip(&data.anchors)
            .enumerate()
            .filter_map(|(k, (&x, &y))| Some((x?, y?, k)))
            .collect();
        if pairs.len() < 3 {
            return Err(ReconstructionError::Anchors);
        }

        // A single survey blunder can dominate a world-space least squares
        // fit. Vote per control in pixels so the gate is independent of units.
        let mut rng = Samples(0x1e7152b8);
        let mut consensus = Vec::new();
        for trial in 0..=data.lens.trials.min(128) {
            let transform = if trial == 0 {
                Alignment::fit(&pairs)
            } else {
                Alignment::fit(&rng.draw::<3>(pairs.len()).map(|k| pairs[k]))
            };
            let Some(transform) = transform else { continue };
            let keep: Vec<_> = pairs
                .iter()
                .copied()
                .filter(|&(_, y, k)| {
                    let x = transform.inverse(y);
                    let mut hits = 0;
                    let mut seen = 0;
                    for (pose, pixel) in self.poses.iter().zip(&data.obs[k]) {
                        let Some(pixel) = *pixel else { continue };
                        seen += 1;
                        if pose
                            .and_then(|p| p.project(x))
                            .is_some_and(|q| q.distance(pixel) <= data.tolerance * 4.)
                        {
                            hits += 1;
                        }
                    }
                    hits >= 2 && hits * 2 >= seen
                })
                .collect();
            if keep.len() > consensus.len() {
                consensus = keep;
            }
            if consensus.len() == pairs.len() || pairs.len() == 3 {
                break;
            }
        }
        if consensus.len() < 3 || consensus.len() * 2 <= pairs.len() {
            return Err(ReconstructionError::Anchors);
        }
        let transform = Alignment::fit(&consensus).ok_or(ReconstructionError::Anchors)?;
        self.similarity(transform.q, transform.scale, transform.translation);
        for (p, control) in self.points.iter_mut().zip(&data.anchors) {
            if control.is_some() {
                *p = None;
            }
        }
        for (_, point, k) in consensus {
            self.points[k] = Some(point);
        }
        Ok(())
    }
}

struct Alignment {
    q: DQuat,
    scale: f64,
    translation: DVec3,
}

impl Alignment {
    fn inverse(&self, p: DVec3) -> DVec3 {
        self.q.conjugate() * (p - self.translation) / self.scale
    }

    fn fit(pairs: &[(DVec3, DVec3, usize)]) -> Option<Self> {
        let n = pairs.len() as f64;
        let x0 = pairs.iter().map(|p| p.0).sum::<DVec3>() / n;
        let y0 = pairs.iter().map(|p| p.1).sum::<DVec3>() / n;
        let covariance = pairs
            .iter()
            .fold(DMat3::ZERO, |sum, &(x, y, _)| sum + outer(y - y0, x - x0));
        let (u, v, _) = bases(covariance)?;
        let q = DQuat::from_mat3(&(u * v.transpose())).normalize();
        let num = pairs
            .iter()
            .map(|&(x, y, _)| (q * (x - x0)).dot(y - y0))
            .sum::<f64>();
        let den = pairs
            .iter()
            .map(|&(x, _, _)| x.distance_squared(x0))
            .sum::<f64>();
        let scale = num / den;
        (scale.is_finite() && scale > 0.).then_some(Self {
            q,
            scale,
            translation: y0 - q * x0 * scale,
        })
    }
}

//! Two-view initialization in calibrated image coordinates.
//! Hartley normalization conditions the linear eight-point fit. A local
//! five-parameter update then enforces a proper rotation and unit baseline.

use super::{
    Input, Pose,
    algebra::{self, Normal, Samples},
    views,
};
use crate::tracking::PlanarTracker;
use glam::{DMat3, DQuat, DVec2, DVec3};

type Pair = (DVec2, DVec2);

fn normalization(pairs: &[Pair], get: fn(Pair) -> DVec2) -> Option<DMat3> {
    let center = pairs.iter().map(|&p| get(p)).sum::<DVec2>() / pairs.len() as f64;
    let dist = pairs
        .iter()
        .map(|&p| get(p).distance_squared(center))
        .sum::<f64>();
    let scale = (2. * pairs.len() as f64 / dist).sqrt();
    scale
        .is_finite()
        .then(|| DMat3::from_scale(DVec2::splat(scale)) * DMat3::from_translation(-center))
}

fn eight(pairs: &[Pair]) -> Option<DMat3> {
    let a = normalization(pairs, |p| p.0)?;
    let b = normalization(pairs, |p| p.1)?;
    let mut n = Normal::default();
    for &(left, right) in pairs {
        let [x, y, _] = (a * left.extend(1.)).to_array();
        let [u, v, _] = (b * right.extend(1.)).to_array();
        n.add([u * x, u * y, u, v * x, v * y, v, x, y, 1.]);
    }
    let m = DMat3::from_cols_array(&n.null()?).transpose();
    Some(b.transpose() * m * a)
}

fn sampson(e: DMat3, (a, b): Pair) -> f64 {
    let left = e * a.extend(1.);
    let right = e.transpose() * b.extend(1.);
    let d = left.truncate().length_squared() + right.truncate().length_squared();
    left.dot(b.extend(1.)).powi(2) / d.max(1e-30)
}

fn consensus(pairs: &[Pair], data: &Input) -> Option<(DMat3, Vec<Pair>)> {
    let mut samples = Samples(0xf1e88c33);
    let gate = data.tolerance.powi(2);
    let mut cost = f64::INFINITY;
    let mut inliers = Vec::new();
    let mut limit = data.lens.trials;
    for step in 0..data.lens.trials {
        if step >= limit {
            break;
        }
        let sample = samples.draw::<8>(pairs.len()).map(|i| pairs[i]);
        let Some(e) = eight(&sample) else { continue };
        let error = pairs.iter().map(|&p| sampson(e, p).min(gate)).sum::<f64>();
        if error >= cost {
            continue;
        }
        let hits: Vec<_> = pairs
            .iter()
            .copied()
            .filter(|&p| sampson(e, p) < gate)
            .collect();
        if hits.len() < 10 {
            continue;
        }
        cost = error;
        let probability = (hits.len() as f64 / pairs.len() as f64).powi(8);
        limit = ((0.001f64.ln() / (-probability).ln_1p()).ceil() as usize).max(64);
        inliers = hits;
    }
    if inliers.len() < 10 {
        return None;
    }
    for _ in 0..3 {
        let fit = eight(&inliers)?;
        let next: Vec<_> = pairs
            .iter()
            .copied()
            .filter(|&p| sampson(fit, p) < gate)
            .collect();
        if next.len() < 10 {
            return None;
        }
        if next == inliers {
            break;
        }
        inliers = next;
    }
    if inliers.len() * 3 < pairs.len() {
        return None;
    }
    Some((eight(&inliers)?, inliers))
}

// Linearize x2 . (t cross R x1). Use two tangent directions for t so
// this fit cannot artificially decrease error by shrinking the baseline.
fn polish(mut pose: Pose, pairs: &[Pair], tolerance: f64) -> Pose {
    for _ in 0..15 {
        let t = pose.offset;
        let (u, v) = t.any_orthonormal_pair();
        let mut h = [0.; 25];
        let mut rhs = [0.; 5];
        for &(a, b) in pairs {
            let x = pose.rotation * a.extend(1.);
            let y = b.extend(1.);
            let line = t.cross(x);
            let reverse = y.cross(t);
            let error = y.dot(line);
            let d = line.truncate().length_squared()
                + (pose.rotation.conjugate() * reverse)
                    .truncate()
                    .length_squared();
            let weight = 1. / (d + error.powi(2) / (4. * tolerance * tolerance)).max(1e-14);
            let w = x.cross(reverse);
            let dt = x.cross(y);
            let row = [w.x, w.y, w.z, dt.dot(u), dt.dot(v)];
            for i in 0..5 {
                rhs[i] -= weight * row[i] * error;
                for j in 0..5 {
                    h[i * 5 + j] += weight * row[i] * row[j];
                }
            }
        }
        for i in 0..5 {
            h[6 * i] += 1e-8;
        }
        if !algebra::solve(&mut h, &mut rhs) {
            break;
        }
        let norm = rhs.iter().map(|v| v * v).sum::<f64>();
        if !(1e-22..0.3).contains(&norm) {
            break;
        }
        let delta = DQuat::from_scaled_axis(DVec3::new(rhs[0], rhs[1], rhs[2]));
        pose.rotation = (delta * pose.rotation).normalize();
        pose.offset = (t + u * rhs[3] + v * rhs[4]).normalize();
    }
    pose
}

fn candidate(data: &Input, pairs: &[Pair]) -> Option<Pose> {
    let (e, hits) = consensus(pairs, data)?;
    // Remove pure rotation and single-plane ambiguity. A homography explains
    // both cases even when the epipolar residual is small.
    let pixels: Vec<_> = hits
        .iter()
        .map(|&(a, b)| ((a * data.focal).as_vec2(), (b * data.focal).as_vec2()))
        .collect();
    let planar = PlanarTracker {
        tolerance: data.lens.tolerance * 1.35,
        ..Default::default()
    };
    if planar
        .estimate(&pixels)
        .is_ok_and(|fit| fit.inliers.len() * 10 >= pixels.len() * 9)
    {
        return None;
    }
    let (left, right, ratio) = algebra::bases(e)?;
    if ratio < 0.55 {
        return None;
    }
    let w = DMat3::from_cols(DVec3::Y, DVec3::NEG_X, DVec3::Z);
    let mut best = None;
    let mut count = 0;
    for turn in [w, w.transpose()] {
        let r = left * turn * right.transpose();
        let rotation = DQuat::from_mat3(&r).normalize();
        for offset in [left.z_axis, -left.z_axis] {
            let pose = Pose { rotation, offset };
            let n = hits
                .iter()
                .filter(|&&(a, b)| {
                    views::intersect(Pose::IDENTITY, a, pose, b, data.min_sine).is_some()
                })
                .count();
            if n > count {
                count = n;
                best = Some(pose);
            }
        }
    }
    if count < 10 || count * 2 < hits.len() {
        return None;
    }
    let pose = polish(best?, &hits, data.tolerance);
    let valid = hits
        .iter()
        .filter(|&&(a, b)| {
            views::intersect(Pose::IDENTITY, a, pose, b, data.min_sine).is_some_and(|p| {
                pose.project(p)
                    .is_some_and(|q| q.distance(b) < data.tolerance * 2.)
            })
        })
        .count();
    (valid >= 10 && valid * 2 >= hits.len()).then_some(pose)
}

pub(super) fn find(data: &Input) -> Option<([usize; 2], Pose)> {
    let mut candidates = Vec::new();
    let mut shifts = Vec::new();
    for a in 0..data.views {
        for b in a + 1..data.views {
            shifts.clear();
            for track in &data.obs {
                if let (Some(x), Some(y)) = (track[a], track[b]) {
                    shifts.push(x.distance(y));
                }
            }
            let n = shifts.len();
            if n < 10 {
                continue;
            }
            // Reward overlap and parallax while ignoring extreme mismatches.
            let median = *shifts.select_nth_unstable_by(n / 2, f64::total_cmp).1;
            candidates.push((n as f64 * median.sqrt(), [a, b]));
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, pair) in candidates.into_iter().take(12) {
        let pairs: Vec<_> = data
            .obs
            .iter()
            .filter_map(|p| Some((p[pair[0]]?, p[pair[1]]?)))
            .collect();
        if let Some(pose) = candidate(data, &pairs) {
            return Some((pair, pose));
        }
    }
    None
}

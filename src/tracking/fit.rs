use super::{Homography, PlanarTracker, Track, TrackingError};
use glam::{DMat3, DVec2, Vec2};

type Pair = (Vec2, Vec2);

pub(super) fn checked(h: DMat3) -> Option<Homography> {
    let d = h.determinant();
    (d.is_finite() && d != 0. && h.inverse().is_finite()).then_some(Homography(h))
}

// Conditioning both point sets makes pivot thresholds independent of image
// size and permits strong perspective even far from the coordinate origin.
fn normalization(points: impl Iterator<Item = Vec2> + Clone, n: f64) -> Option<DMat3> {
    let center = points.clone().map(|p| p.as_dvec2()).sum::<DVec2>() / n;
    let variance = points
        .map(|p| center.distance_squared(p.as_dvec2()))
        .sum::<f64>()
        / n;
    let scale = (2. / variance).sqrt();
    scale
        .is_finite()
        .then(|| DMat3::from_scale(DVec2::splat(scale)) * DMat3::from_translation(-center))
}

pub(super) fn solve(points: &[Pair]) -> Option<Homography> {
    let src = normalization(points.iter().map(|p| p.0), points.len() as f64)?;
    let dst = normalization(points.iter().map(|p| p.1), points.len() as f64)?;
    let mut system = [[0.; 9]; 8];
    for &(a, b) in points {
        let [x, y] = (src * a.as_dvec2().extend(1.)).truncate().to_array();
        let [u, v] = (dst * b.as_dvec2().extend(1.)).truncate().to_array();
        for row in [
            [x, y, 1., 0., 0., 0., -u * x, -u * y, u],
            [0., 0., 0., x, y, 1., -v * x, -v * y, v],
        ] {
            for (i, r) in system.iter_mut().enumerate() {
                for (c, &k) in r.iter_mut().zip(&row) {
                    *c += row[i] * k;
                }
            }
        }
    }
    // Solve the eight normal equations with partial pivoting.
    for i in 0..8 {
        let pivot = (i..8).max_by(|&a, &b| system[a][i].abs().total_cmp(&system[b][i].abs()))?;
        system.swap(i, pivot);
        let d = system[i][i];
        if d.abs() < 1e-10 {
            return None;
        }
        for k in &mut system[i][i..] {
            *k /= d;
        }
        let row = system[i];
        for (j, r) in system.iter_mut().enumerate() {
            if i == j {
                continue;
            }
            let weight = r[i];
            for k in i..9 {
                r[k] -= weight * row[k];
            }
        }
    }
    let [a, b, c, d, e, f, g, h] = system.map(|r| r[8]);
    let m = DMat3::from_cols_array(&[a, d, g, b, e, h, c, f, 1.]);
    if m.determinant().abs() < 1e-10 {
        return None;
    }
    checked(dst.inverse() * m * src)
}

fn score(h: Homography, pairs: &[Pair], tol: f32, hits: &mut Vec<Pair>) -> f64 {
    let inv = h.inverse();
    hits.clear();
    let mut error = 0.;
    for &(a, b) in pairs {
        if let (Some(p), Some(q)) = (h.map(a), inv.map(b)) {
            let e = (p.distance_squared(b) + q.distance_squared(a)) * 0.5;
            if e <= tol * tol {
                hits.push((a, b));
                error += f64::from(e);
            }
        }
    }
    error
}

pub(super) fn consensus(settings: PlanarTracker, pairs: &[Pair]) -> Result<Track, TrackingError> {
    if pairs.len() < settings.min_inliers {
        return Err(TrackingError::Lost);
    }
    let mut seed = 0x8724b9e4u32;
    let mut best = Vec::new();
    let mut trial = Vec::new();
    let mut cost = f64::INFINITY;
    let mut budget = 1200;
    for iteration in 0..1200 {
        if iteration >= budget {
            break;
        }
        let mut ids = [usize::MAX; 4];
        for i in 0..4 {
            loop {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let k = seed as usize % pairs.len();
                if !ids[..i].contains(&k) {
                    ids[i] = k;
                    break;
                }
            }
        }
        let Some(h) = solve(&ids.map(|i| pairs[i])) else {
            continue;
        };
        let error = score(h, pairs, settings.tolerance, &mut trial);
        if trial.len() > best.len() || (trial.len() == best.len() && error < cost) {
            std::mem::swap(&mut best, &mut trial);
            cost = error;
            let probability = (best.len() as f64 / pairs.len() as f64).powi(4);
            // 99.9% confidence of having sampled an all-inlier set.
            budget = ((0.001f64.ln() / (-probability).ln_1p()).ceil() as usize).clamp(32, 1200);
        }
    }
    if best.len() < settings.min_inliers {
        return Err(TrackingError::Lost);
    }
    let mut motion = solve(&best).ok_or(TrackingError::Degenerate)?;
    for _ in 0..4 {
        score(motion, pairs, settings.tolerance, &mut trial);
        if trial == best {
            break;
        }
        if trial.len() < settings.min_inliers {
            return Err(TrackingError::Lost);
        }
        std::mem::swap(&mut best, &mut trial);
        motion = solve(&best).ok_or(TrackingError::Degenerate)?;
    }
    score(motion, pairs, settings.tolerance, &mut best);
    if best.len() < settings.min_inliers {
        return Err(TrackingError::Lost);
    }
    let mut sum = 0.;
    for &(p, q) in &best {
        sum += motion
            .map(p)
            .ok_or(TrackingError::Degenerate)?
            .distance_squared(q);
    }
    Ok(Track {
        motion,
        rms: (sum / best.len() as f32).sqrt(),
        inliers: best,
    })
}

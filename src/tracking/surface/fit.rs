use super::{SurfaceMatch, SurfaceMesh, SurfaceTrack, SurfaceTracker, patch::Hit};
use crate::tracking::reconstruction::algebra::solve;
use glam::{Vec2, vec2};

pub(super) fn median(points: &[Vec2]) -> Vec2 {
    let component = |k: usize| {
        let mut v: Vec<_> = points.iter().map(|p| p[k]).collect();
        let mid = v.len() / 2;
        *v.select_nth_unstable_by(mid, f32::total_cmp).1
    };
    vec2(component(0), component(1))
}

/// Weighted least squares on changes to the predicted mesh. A small penalty
/// on strain, bending and twist propagates motion through unsupported cells.
struct System {
    a: Vec<f64>,
    x: Vec<f64>,
    y: Vec<f64>,
}

impl System {
    fn new([w, h]: [usize; 2]) -> Self {
        let n = w * h;
        let mut result = Self {
            a: vec![0.; n * n],
            x: vec![0.; n],
            y: vec![0.; n],
        };
        for i in 0..n {
            result.a[i * n + i] += 0.01;
            let (x, y) = (i % w, i / w);
            for (d, left) in [(1, w - x), (w, h - y)] {
                if left >= 2 {
                    result.add([i, i + d], [1., -1.], 0.06, Vec2::ZERO);
                }
                if left >= 3 {
                    result.add([i, i + d, i + 2 * d], [1., -2., 1.], 0.18, Vec2::ZERO);
                }
            }
            if x + 1 < w && y + 1 < h {
                result.add(
                    [i, i + 1, i + w, i + w + 1],
                    [1., -1., -1., 1.],
                    0.27,
                    Vec2::ZERO,
                );
            }
        }
        result
    }

    fn add<const N: usize>(&mut self, ids: [usize; N], row: [f32; N], weight: f32, target: Vec2) {
        let n = self.x.len();
        for (i, r) in ids.into_iter().zip(row) {
            let scale = (r * weight) as f64;
            self.x[i] += scale * target.x as f64;
            self.y[i] += scale * target.y as f64;
            for (j, c) in ids.into_iter().zip(row) {
                self.a[i * n + j] += scale * c as f64;
            }
        }
    }

    fn update(mut self, vertices: &mut [Vec2], base: &[Vec2]) -> Option<()> {
        if !solve(&mut self.a.clone(), &mut self.x) || !solve(&mut self.a, &mut self.y) {
            return None;
        }
        for (i, v) in vertices.iter_mut().enumerate() {
            *v = base[i] + vec2(self.x[i] as f32, self.y[i] as f32);
        }
        Some(())
    }
}

impl SurfaceTracker {
    pub(super) fn fit(&self, prediction: &[Vec2], hits: &[Option<Hit>]) -> Option<SurfaceTrack> {
        let samples = || {
            hits.iter()
                .zip(&self.patches)
                .filter_map(|(h, p)| h.map(|hit| (p.center, hit)))
        };
        let shifts: Vec<_> = samples()
            .map(|(row, h)| h.point - row.at(prediction))
            .collect();
        let minimum = self.patches.len().div_ceil(4).max(9);
        if shifts.len() < minimum {
            return None;
        }
        let shift = median(&shifts);
        let base: Vec<_> = prediction.iter().map(|&p| p + shift).collect();
        let mut vertices = base.clone();
        for gate in [8., 4., 2.5, 1.75] {
            let mut system = System::new(self.reference.grid);
            for (row, hit) in samples() {
                let e2 = hit.point.distance_squared(row.at(&vertices));
                let robust = (1. + e2 / (gate * gate)).recip().powi(2);
                let quality = ((hit.score - 0.6) / 0.4).powi(2);
                system.add(
                    row.index,
                    row.weight,
                    robust * quality,
                    hit.point - row.at(&base),
                );
            }
            system.update(&mut vertices, &base)?;
        }
        let mesh = SurfaceMesh::new(self.reference.grid, vertices).ok()?;
        if mesh
            .triangles()
            .any(|t| !(0.18..=5.).contains(&(mesh.area(t) / self.reference.area(t))))
        {
            return None;
        }
        let mut evidence = vec![0.; base.len()];
        let mut possible = vec![0.; base.len()];
        let mut matches = Vec::with_capacity(hits.len());
        let mut inliers = 0;
        let mut error = 0.;
        let mut lo = Vec2::ONE;
        let mut hi = Vec2::ZERO;
        for (id, hit) in hits.iter().enumerate() {
            let row = self.patches[id].center;
            let predicted = row.at(&mesh.vertices);
            let observed = hit.filter(|h| h.point.distance_squared(predicted) <= 2.5 * 2.5);
            let score = observed.map_or(0., |h| h.score);
            let reference = self.features[id].center;
            if let Some(h) = observed {
                inliers += 1;
                error += predicted.distance_squared(h.point);
                let uv = (reference - self.lo) / self.extent;
                lo = lo.min(uv);
                hi = hi.max(uv);
            }
            for (i, w) in row.index.into_iter().zip(row.weight) {
                possible[i] += w;
                evidence[i] += w * score;
            }
            matches.push(SurfaceMatch {
                id,
                reference,
                observed: observed.map(|h| h.point),
                correlation: score,
                recovered_after: if observed.is_some() {
                    self.absent[id]
                } else {
                    0
                },
            });
        }
        if inliers < minimum || (hi - lo).min_element() < 0.43 {
            return None;
        }
        let rms = (error / inliers as f32).sqrt();
        if rms > 1.5 {
            return None;
        }
        let confidence = evidence
            .into_iter()
            .zip(possible)
            .map(|(a, b)| a / b.max(1.))
            .collect();
        Some(SurfaceTrack {
            mesh,
            confidence,
            matches,
            inliers,
            rms,
            recovered_after: self.missed,
        })
    }
}

use super::mesh::Row;
use crate::tracking::features::{Feature, Gray, R, SIZE};
use glam::{IVec2, Vec2, ivec2, vec2};

pub(super) struct Patch {
    pub center: Row,
    samples: [Row; SIZE],
}

#[derive(Clone, Copy)]
pub(super) struct Hit {
    pub point: Vec2,
    pub score: f32,
}

impl Patch {
    pub fn new(feature: &Feature, grid: [usize; 2], lo: Vec2, extent: Vec2) -> Self {
        let row = |p| Row::new(grid, (p - lo) / extent);
        Self {
            center: row(feature.center),
            samples: std::array::from_fn(|i| {
                let side = 2 * R + 1;
                row(feature.center + vec2((i % side) as f32, (i / side) as f32)
                    - Vec2::splat(R as f32))
            }),
        }
    }

    // Warp all texel offsets through the current mesh. Their bilinear
    // weights are invariant under integer translations of the warped patch.
    pub fn search(
        &self,
        f: &Feature,
        image: &Gray,
        prediction: &[Vec2],
        radius: i32,
        visibility: Option<&[u8]>,
    ) -> Option<Hit> {
        let w = image.width;
        let mut lo = IVec2::splat(-radius);
        let mut hi = IVec2::splat(radius);
        let mut taps = [(0isize, 0., 0., 0.); SIZE];
        for ((tap, s), &reference) in taps.iter_mut().zip(&self.samples).zip(&f.descriptor) {
            let p = s.at(prediction) - Vec2::splat(0.5);
            let base = p.floor().as_ivec2();
            lo = lo.max(-base);
            hi = hi.min(ivec2(w as i32 - 2, image.height as i32 - 2) - base);
            *tap = (
                (base.y * w as i32 + base.x) as isize,
                p.x - base.x as f32,
                p.y - base.y as f32,
                reference,
            );
        }
        if lo.cmpgt(hi).any() {
            return None;
        }
        let center = self.center.at(prediction);
        let pixel = center.floor().as_ivec2();
        let score = |delta: IVec2| {
            if delta.cmplt(lo).any() || delta.cmpgt(hi).any() {
                return -1.;
            }
            if let Some(mask) = visibility {
                let p = pixel + delta;
                if mask[p.y as usize * w + p.x as usize] < 128 {
                    return -1.;
                }
            }
            let shift = delta.y as isize * w as isize + delta.x as isize;
            let (mut sum, mut energy, mut dot) = (0., 0., 0.);
            for &(base, x, y, r) in &taps {
                let i = (base + shift) as usize;
                let p = &image.pixels;
                let t = p[i] + x * (p[i + 1] - p[i]);
                let b = p[i + w] + x * (p[i + w + 1] - p[i + w]);
                let v = t + y * (b - t);
                sum += v;
                energy += v * v;
                dot += v * r;
            }
            let variance = energy - sum * sum / SIZE as f32;
            if variance < SIZE as f32 {
                return -1.;
            }
            (dot / variance.sqrt()).min(1.)
        };
        let mut best = IVec2::ZERO;
        let mut peak = -1.;
        let mut second: f32 = -1.;
        let stride = if radius > 4 { 2 } else { 1 };
        for y in (lo.y..=hi.y).step_by(stride) {
            for x in (lo.x..=hi.x).step_by(stride) {
                let delta = ivec2(x, y);
                let value = score(delta);
                if value > peak {
                    if (best - delta).length_squared() > 9 {
                        second = second.max(peak);
                    }
                    peak = value;
                    best = delta;
                } else if (best - delta).length_squared() > 9 {
                    second = second.max(value);
                }
            }
        }
        if stride > 1 {
            let coarse = best;
            for y in -1..=1 {
                for x in -1..=1 {
                    let p = coarse + ivec2(x, y);
                    let value = score(p);
                    if value > peak {
                        best = p;
                        peak = value;
                    }
                }
            }
        }
        if peak < 0.70 || peak - second < 0.025 {
            return None;
        }
        let refine = |axis| {
            // At an exact match the asymmetric neighborhoods of an
            // otherwise identical patch must not bias the peak.
            if peak >= 0.9999 {
                return 0.;
            }
            let l = score(best - axis);
            let r = score(best + axis);
            if l <= -1. || r <= -1. {
                return 0.;
            }
            (0.5 * (r - l) / (2. * peak - l - r).max(1e-6)).clamp(-0.6, 0.6)
        };
        let offset = best.as_vec2() + vec2(refine(IVec2::X), refine(IVec2::Y));
        let point = center + offset;
        if let Some(mask) = visibility
            && (point.min_element() < 0.
                || point.x >= w as f32
                || point.y >= image.height as f32
                || mask[point.y as usize * w + point.x as usize] < 128)
        {
            return None;
        }
        Some(Hit { point, score: peak })
    }
}

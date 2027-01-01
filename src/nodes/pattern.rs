//! Periodic gradient and cellular kernels. As in Bloodshot's tex2d_worley,
//! wrap the site hash but keep the distance in the unwrapped cell frame.

use super::Op;
use glam::{IVec2, Vec2, Vec3};
use std::f32::consts::{FRAC_1_SQRT_2, TAU};

#[derive(Clone, Copy, Debug)]
pub enum Voronoi {
    /// Distance to the nearest site in cell units.
    Distance,
    /// Difference between second and first distances, zero on cell boundaries.
    Edge,
    /// One random value per cell.
    Cell,
}

fn hash(cell: IVec2, period: IVec2, seed: u32) -> u32 {
    let x = cell.x.rem_euclid(period.x) as u32;
    let y = cell.y.rem_euclid(period.y) as u32;
    let h = x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b) ^ seed;
    let h = (h ^ (h >> 16)).wrapping_mul(0x7feb352d);
    let h = (h ^ (h >> 15)).wrapping_mul(0x846ca68b);
    h ^ (h >> 16)
}

// Quintic fade has continuous second derivatives across lattice boundaries.
fn perlin(uv: Vec2, period: IVec2, seed: u32) -> f32 {
    const S: f32 = FRAC_1_SQRT_2;
    const GRADIENTS: [Vec2; 8] = [
        Vec2::X,
        Vec2::Y,
        Vec2::NEG_X,
        Vec2::NEG_Y,
        Vec2::new(S, S),
        Vec2::new(-S, S),
        Vec2::new(S, -S),
        Vec2::new(-S, -S),
    ];
    let p = uv * period.as_vec2();
    let cell = p.floor().as_ivec2();
    let d = p - p.floor();
    let f = d * d * d * (d * (d * 6. - 15.) + 10.);
    let at = |offset: IVec2| {
        let index = (hash(cell + offset, period, seed) & 7) as usize;
        GRADIENTS[index].dot(d - offset.as_vec2())
    };
    let row = |y| {
        let a = at(IVec2::new(0, y));
        a + (at(IVec2::new(1, y)) - a) * f.x
    };
    let top = row(0);
    top + (row(1) - top) * f.y
}

pub(super) fn noise(uv: Vec2, cells: [u32; 2], octaves: u8, seed: u32) -> f32 {
    let mut period = IVec2::new(cells[0] as i32, cells[1] as i32);
    let (mut sum, mut weight, mut amplitude) = (0., 0., 1.);
    for octave in 0..octaves {
        let salt = seed.wrapping_add(u32::from(octave).wrapping_mul(0x9e3779b9));
        sum += amplitude * perlin(uv, period, salt);
        weight += amplitude;
        period *= 2;
        amplitude *= 0.5;
    }
    (0.5 + sum / weight).clamp(0., 1.)
}

pub(super) fn voronoi(uv: Vec2, cells: [u32; 2], seed: u32, mode: Voronoi) -> f32 {
    let period = IVec2::new(cells[0] as i32, cells[1] as i32);
    let p = uv * period.as_vec2();
    let cell = p.floor().as_ivec2();
    let f = p - p.floor();
    let (mut nearest, mut second, mut id) = (f32::INFINITY, f32::INFINITY, 0u32);
    // The full 5x5 neighborhood bounds both nearest distances. Visit the
    // center first so the lower-bound test can skip most distant sites.
    for y in [0, -1, 1, -2, 2] {
        for x in [0, -1, 1, -2, 2] {
            let delta = IVec2::new(x, y);
            let local = f - delta.as_vec2();
            if (local - local.clamp(Vec2::ZERO, Vec2::ONE)).length_squared() >= second {
                continue;
            }
            let h = hash(cell + delta, period, seed);
            let site = Vec2::new((h & 65535) as f32, (h >> 16) as f32) / 65536.0;
            let d = (local - site).length_squared();
            if d < nearest {
                second = nearest;
                nearest = d;
                id = h;
            } else {
                second = second.min(d);
            }
        }
    }
    match mode {
        Voronoi::Distance => nearest.sqrt(),
        Voronoi::Edge => second.sqrt() - nearest.sqrt(),
        Voronoi::Cell => (id >> 8) as f32 / 16777216.0,
    }
}

impl Op {
    pub(super) fn valid(&self) -> bool {
        let valid_cells = |cells: &[u32; 2]| cells.iter().all(|n| (1..=65536).contains(n));
        match self {
            Self::Uniform(driver) => driver.valid(),
            Self::Mapped(field) => field.valid(),
            Self::Math(op) => op.valid(),
            Self::Noise(cells, n, _) => valid_cells(cells) && (1..=12).contains(n),
            Self::Voronoi(cells, ..) => valid_cells(cells),
            Self::Constant(v) => v.is_finite(),
            Self::Wave(cycles) | Self::Radius(cycles) => cycles.is_finite(),
            Self::Rings(center, n) => center.is_finite() && n.is_finite(),
            Self::Ramp(stops) => {
                stops.len() >= 2
                    && stops.iter().all(|(t, v)| t.is_finite() && v.is_finite())
                    && stops.windows(2).all(|s| s[0].0 < s[1].0)
            }
            Self::Smoothstep(a, b) => a.is_finite() && b.is_finite() && a < b,
            _ => true,
        }
    }
    #[inline]
    pub(super) fn eval(&self, uv: Vec2, values: &[Vec3], [a, b, c]: [usize; 3]) -> Vec3 {
        let wave = |phase: f32| Vec3::splat(0.5 - 0.5 * (TAU * (phase + values[a].x)).cos());
        match self {
            Self::Uniform(_) => unreachable!("drivers are resolved once when binding inputs"),
            Self::Mapped(field) => field.eval(values[a].truncate()),
            Self::Math(op) => op.eval(values[a], values[b], values[c]),
            Self::Constant(value) => *value,
            Self::Radius(center) => Vec3::splat(uv.distance(*center)),
            Self::Axis(axis) => Vec3::splat(uv[*axis]),
            Self::Noise(cells, n, seed) => Vec3::splat(noise(uv, *cells, *n, *seed)),
            Self::Voronoi(cells, seed, mode) => Vec3::splat(voronoi(uv, *cells, *seed, *mode)),
            Self::Wave(cycles) => wave(uv.dot(*cycles)),
            Self::Rings(center, n) => wave(uv.distance(*center) * n),
            Self::Ramp(stops) => {
                let t = values[a].x;
                let i = stops.partition_point(|s| s.0 <= t);
                if i == 0 {
                    return stops[0].1;
                }
                let (x, left) = stops[i - 1];
                if i == stops.len() {
                    return left;
                }
                let (y, right) = stops[i];
                left.lerp(right, (t - x) / (y - x))
            }
            Self::Smoothstep(lo, hi) => {
                let t = ((values[a].x - lo) / (hi - lo)).clamp(0., 1.);
                Vec3::splat(t * t * (3. - 2. * t))
            }
            Self::Mix => values[b].lerp(values[c], values[a].x.clamp(0., 1.)),
            Self::Add => values[a] + values[b],
            Self::Multiply => values[a] * values[b],
        }
    }
}

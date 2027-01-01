//! Continuous tests on curved material trajectories, in normalized time.
//! Each witness plane supplies a lower bound on the next possible impact.
//! Unlike endpoint interpolation the bound remains valid at a turning point.
use super::{DVec3, blend, fallback};

#[derive(Clone, Copy)]
pub(crate) struct Point {
    pub position: DVec3,
    pub velocity: DVec3,
}

pub(crate) struct Crossing {
    pub time: f64,
    pub normal: DVec3,
    pub weights: DVec3,
    pub surface: Point,
    pub closing: f64,
}

/// Lower root of gap - closing t - acceleration t² / 2. The sign
/// choice avoids subtracting nearly equal numbers on fast approaches.
pub(crate) fn lower_root(gap: f64, closing: f64, acceleration: f64) -> f64 {
    if acceleration == 0. {
        if closing > 0. {
            return gap / closing;
        }
        return f64::INFINITY;
    }
    let root = (closing * closing + 2. * acceleration * gap).sqrt();
    if closing >= 0. {
        2. * gap / (root + closing)
    } else {
        (root - closing) / acceleration
    }
}

/// A budget exhaustion asks the caller to shorten the interval. A near
/// parallel skim can otherwise demand an unbounded number of samples.
pub(crate) fn sweep<const A: usize, const B: usize>(
    at: impl Fn(f64) -> ([Point; A], [Point; B]),
    acceleration: impl Fn(DVec3) -> f64,
    radius: f64,
    tolerance: f64,
    witness: impl Fn([DVec3; A], [DVec3; B]) -> (DVec3, DVec3),
) -> Result<Option<Crossing>, f64> {
    let mut time = 0.;
    let mut previous = None;
    for _ in 0..64 {
        let (x, y) = at(time);
        let a = x.map(|p| p.position);
        let b = y.map(|p| p.position);
        let (u, v) = witness(a, b);
        let surface = blend(b, v);
        let delta = blend(a, u) - surface;
        let d = delta.length();
        if d <= radius + tolerance {
            let velocity = blend(y.map(|p| p.velocity), v);
            let approach = velocity - blend(x.map(|p| p.velocity), u);
            let normal = if d > tolerance * 0.01 {
                delta / d
            } else if let Some(n) = previous {
                n
            } else {
                let n = fallback(a, b);
                if n.dot(approach) < 0. { -n } else { n }
            };
            return Ok(Some(Crossing {
                time,
                normal,
                weights: u,
                surface: Point {
                    position: surface,
                    velocity,
                },
                closing: normal.dot(approach),
            }));
        }
        let n = delta / d;
        let bound = acceleration(n);
        let mut advance = f64::INFINITY;
        // The separating axis is frozen only for this inequality. The
        // next iteration resamples the actual curve and its derivative.
        for p in x {
            for q in y {
                // By the closest-point condition the whole Minkowski
                // difference lies beyond d along n. Computing tiny gaps
                // by projection alone loses precision at nearly coplanar
                // facets when n comes from two interpolated witnesses.
                let gap = (p.position - q.position).dot(n).max(d) - radius;
                let closing = (q.velocity - p.velocity).dot(n);
                advance = advance.min(lower_root(gap, closing, bound));
            }
        }
        if time + advance > 1. {
            return Ok(None);
        }
        if time + advance <= time {
            return Err(time);
        }
        previous = Some(n);
        time += advance;
    }
    Err(time)
}

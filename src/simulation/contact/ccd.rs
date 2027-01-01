//! Continuous collision detection for linearly moving convex features.
use super::DVec3;

pub(crate) mod curve;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Motion {
    pub start: DVec3,
    pub end: DVec3,
}

impl Motion {
    #[inline]
    fn at(self, t: f64) -> DVec3 {
        self.start.lerp(self.end, t)
    }
}

fn parameter(p: DVec3, a: DVec3, b: DVec3) -> f64 {
    let edge = b - a;
    let length2 = edge.length_squared();
    if length2 == 0. {
        0.
    } else {
        ((p - a).dot(edge) / length2).clamp(0., 1.)
    }
}

#[inline]
pub(crate) fn blend<const N: usize>(p: [DVec3; N], w: DVec3) -> DVec3 {
    let mut value = DVec3::ZERO;
    for i in 0..N {
        value += p[i] * w[i];
    }
    value
}

/// Barycentrics of the closest point on the *closed* triangle. A collapsed
/// face reduces to its longest surviving edge or a single vertex.
pub(crate) fn closest(p: DVec3, tri: [DVec3; 3]) -> DVec3 {
    let [a, b, c] = tri;
    let normal = (b - a).cross(c - a);
    if normal.length_squared() > 0. {
        let coordinates = DVec3::new(
            normal.dot((b - p).cross(c - p)),
            normal.dot((c - p).cross(a - p)),
            normal.dot((a - p).cross(b - p)),
        );
        if coordinates.min_element() >= 0. && coordinates.element_sum() > 0. {
            return coordinates / coordinates.element_sum();
        }
    }
    let mut best = (f64::INFINITY, DVec3::X);
    for [i, j] in [[0, 1], [1, 2], [2, 0]] {
        let t = parameter(p, tri[i], tri[j]);
        let distance = tri[i].lerp(tri[j], t).distance_squared(p);
        if distance < best.0 {
            let mut weights = DVec3::ZERO;
            weights[i] = 1. - t;
            weights[j] = t;
            best = (distance, weights);
        }
    }
    best.1
}

pub(crate) fn point_face([point]: [DVec3; 1], face: [DVec3; 3]) -> (DVec3, DVec3) {
    (DVec3::X, closest(point, face))
}

pub(super) fn face_point(face: [DVec3; 3], [point]: [DVec3; 1]) -> (DVec3, DVec3) {
    (closest(point, face), DVec3::X)
}

fn weights(t: f64) -> DVec3 {
    DVec3::new(1. - t, t, 0.)
}

pub(crate) fn edge_edge([a, b]: [DVec3; 2], [c, d]: [DVec3; 2]) -> (DVec3, DVec3) {
    let (u, v, w) = (b - a, d - c, c - a);
    let n = u.cross(v);
    let det = n.length_squared();
    if det > 1e-24 * u.length_squared() * v.length_squared() {
        let s = w.cross(v).dot(n) / det;
        let t = w.cross(u).dot(n) / det;
        if (0.0..=1.).contains(&s) && (0.0..=1.).contains(&t) {
            return (weights(s), weights(t));
        }
    } else {
        // A parallel overlap has infinitely many minimizers. Prefer a
        // central witness so pinned endpoints do not absorb all leverage.
        let s = (parameter(c, a, b) + parameter(d, a, b)) * 0.5;
        let t = parameter(a.lerp(b, s), c, d);
        return (weights(s), weights(t));
    }
    let mut best = (f64::INFINITY, 0., 0.);
    for (s, t) in [
        (0., parameter(a, c, d)),
        (1., parameter(b, c, d)),
        (parameter(c, a, b), 0.),
        (parameter(d, a, b), 1.),
    ] {
        let distance = a.lerp(b, s).distance_squared(c.lerp(d, t));
        if distance < best.0 {
            best = (distance, s, t);
        }
    }
    (weights(best.1), weights(best.2))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Hit {
    pub time: f64,
    pub depth: f64,
    pub normal: DVec3,
    pub weights: DVec3,
    pub surface: DVec3,
    pub travel: DVec3,
    pub tolerance: f64,
}

fn fallback<const A: usize, const B: usize>(a: [DVec3; A], b: [DVec3; B]) -> DVec3 {
    let n = if B == 3 {
        (b[1] - b[0]).cross(b[2] - b[0])
    } else if A == 3 {
        (a[1] - a[0]).cross(a[2] - a[0])
    } else {
        (a[1] - a[0]).cross(b[1] - b[0])
    };
    n.normalize_or(DVec3::Y)
}

/// Each witness normal separates two convex features. Projecting every
/// corner pair onto that normal gives linear gaps over time. No impact
/// can occur before the first of those gaps reaches clearance.
pub(crate) fn sweep<const A: usize, const B: usize>(
    a: [Motion; A],
    b: [Motion; B],
    radius: f64,
    tolerance: f64,
    witness: impl Fn([DVec3; A], [DVec3; B]) -> (DVec3, DVec3),
) -> Option<Hit> {
    let mut time = 0.;
    let mut incoming = None;
    for _ in 0..24 {
        let x = a.map(|v| v.at(time));
        let y = b.map(|v| v.at(time));
        let (wa, wb) = witness(x, y);
        let offset = blend(x, wa) - blend(y, wb);
        let distance = offset.length();
        if distance <= radius + tolerance {
            let normal = if distance > tolerance * 0.01 {
                offset / distance
            } else {
                incoming.unwrap_or_else(|| fallback(x, y))
            };
            let surface = blend(b.map(|v| v.end), wb);
            let depth = radius - normal.dot(blend(a.map(|v| v.end), wa) - surface);
            return (depth >= -tolerance).then(|| Hit {
                time,
                depth: depth.max(0.),
                normal,
                weights: wa,
                surface,
                travel: surface - blend(b.map(|v| v.start), wb),
                tolerance,
            });
        }
        if time >= 1. {
            return None;
        }
        let n = offset / distance;
        let mut advance = f64::INFINITY;
        for i in 0..A {
            for j in 0..B {
                let velocity = (a[i].end - a[i].start) - (b[j].end - b[j].start);
                let speed = -velocity.dot(n);
                if speed > 0. {
                    let gap = n.dot(x[i] - y[j]) - radius;
                    advance = advance.min(gap / speed);
                }
            }
        }
        if !advance.is_finite() || advance <= 0. {
            return None;
        }
        incoming = Some(n);
        time = (time + advance).min(1.);
    }
    None
}

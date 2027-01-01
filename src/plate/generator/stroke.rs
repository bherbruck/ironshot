//! Arc length in contour order. Match Bloodshot's adaptive five-point
//! quadrature, partitioning at component reversals before integration.
use ironshot::glam::DVec2 as Point;
use tiny_skia::{Path, PathBuilder, PathSegment};

struct Speed {
    a: Point,
    b: Point,
    c: Point,
}

impl Speed {
    fn new([p, q, r, s]: [Point; 4]) -> Self {
        let (u, v, w) = (q - p, r - q, s - r);
        Self {
            a: (u - 2. * v + w) * 3.,
            b: (v - u) * 6.,
            c: u * 3.,
        }
    }
    fn at(&self, t: f64) -> f64 {
        ((self.a * t + self.b) * t + self.c).length()
    }

    fn panel(&self, a: f64, b: f64) -> f64 {
        let m = (a + b) * 0.5;
        let h = (b - a) * 0.5;
        let u = h * 0.5384693101056831;
        let v = h * 0.906179845938664;
        h * (0.5688888888888889 * self.at(m)
            + 0.4786286704993665 * (self.at(m - u) + self.at(m + u))
            + 0.2369268850561891 * (self.at(m - v) + self.at(m + v)))
    }

    fn integrate(&self, a: f64, b: f64, whole: f64, depth: u32) -> f64 {
        let m = (a + b) * 0.5;
        let left = self.panel(a, m);
        let right = self.panel(m, b);
        let sum = left + right;
        if depth == 0 || (sum - whole).abs() <= 1e-9 * (1. + sum) {
            sum
        } else {
            self.integrate(a, m, left, depth - 1) + self.integrate(m, b, right, depth - 1)
        }
    }

    fn length(&self, t: f64) -> f64 {
        let roots = |k: usize| {
            let (a, b, c) = (self.a[k], 0.5 * self.b[k], self.c[k]);
            let d = b * b - a * c;
            if d < 0. {
                return [0.; 2];
            }
            let r = -b - d.sqrt().copysign(b);
            [
                if a == 0. { 0. } else { r / a },
                if r == 0. { 0. } else { c / r },
            ]
        };
        let [u, v] = roots(0);
        let [w, x] = roots(1);
        let mut stops = [u, v, w, x, t];
        stops.sort_unstable_by(f64::total_cmp);
        let mut a = 0.;
        let mut total = 0.;
        for b in stops {
            if b > a && b <= t {
                total += self.integrate(a, b, self.panel(a, b), 16);
                a = b;
            }
        }
        total
    }

    // The speed can vanish. Stay inside the bracket even when a Newton
    // step is singular or would overshoot the remaining interval.
    fn parameter(&self, d: f64, length: f64) -> f64 {
        if d <= 0. {
            return 0.;
        }
        if d >= length {
            return 1.;
        }
        let (mut a, mut b) = (0., 1.);
        let mut t = d / length;
        for _ in 0..32 {
            let err = self.length(t) - d;
            if err.abs() <= 1e-10 * (1. + length) {
                break;
            }
            if err > 0. {
                b = t;
            } else {
                a = t;
            }
            let next = t - err / self.at(t);
            t = if next > a && next < b {
                next
            } else {
                (a + b) * 0.5
            };
        }
        t
    }
}

fn split([a, b, c, d]: [Point; 4], t: f64) -> ([Point; 4], [Point; 4]) {
    let (u, v, w) = (a.lerp(b, t), b.lerp(c, t), c.lerp(d, t));
    let (p, q) = (u.lerp(v, t), v.lerp(w, t));
    let m = p.lerp(q, t);
    ([a, u, p, m], [m, q, w, d])
}

struct Segment {
    points: [Point; 4],
    speed: Option<Speed>,
    length: f64,
    first: bool,
}

impl Segment {
    fn slice(&self, start: f64, end: f64) -> [Point; 4] {
        let p = self.points;
        if start <= 0. && end >= self.length {
            return p;
        }
        if let Some(speed) = &self.speed {
            let left = speed.parameter(start, self.length);
            let right = speed.parameter(end, self.length);
            split(split(p, right).0, left / right).1
        } else {
            let a = p[0].lerp(p[3], start / self.length);
            let b = p[0].lerp(p[3], end / self.length);
            [a, a, b, b]
        }
    }
}

pub(super) fn trim(path: &Path, start: f32, end: f32) -> Option<Path> {
    let point = |p: tiny_skia::Point| Point::new(p.x as f64, p.y as f64);
    let mut current = Point::ZERO;
    let mut origin = Point::ZERO;
    let mut first = true;
    let mut segments = Vec::new();
    let mut total = 0.;
    for command in path.segments() {
        let (points, cubic) = match command {
            PathSegment::MoveTo(p) => {
                origin = point(p);
                current = origin;
                first = true;
                continue;
            }
            PathSegment::LineTo(p) => ([current, current, point(p), point(p)], false),
            PathSegment::Close => ([current, current, origin, origin], false),
            PathSegment::CubicTo(p, q, r) => ([current, point(p), point(q), point(r)], true),
            PathSegment::QuadTo(_, _) => unreachable!("v1 paths have no quadratic commands"),
        };
        let speed = cubic.then(|| Speed::new(points));
        let length = speed
            .as_ref()
            .map_or_else(|| current.distance(points[3]), |s| s.length(1.));
        current = points[3];
        if length > 0. {
            total += length;
            segments.push(Segment {
                points,
                speed,
                length,
                first,
            });
            first = false;
        }
    }
    let (lo, hi) = (start as f64 * total / 100., end as f64 * total / 100.);
    let eps = total * 8. * f64::EPSILON;
    let mut out = PathBuilder::new();
    let mut offset = 0.;
    let mut pen = false;
    for seg in segments {
        let a = (lo - offset).max(0.);
        let b = (hi - offset).min(seg.length);
        offset += seg.length;
        if b <= a + eps {
            continue;
        }
        let [p, c, d, q] = seg.slice(a, b).map(|p| p.as_vec2());
        if !pen || seg.first {
            out.move_to(p.x, p.y);
        }
        if seg.speed.is_some() {
            out.cubic_to(c.x, c.y, d.x, d.y, q.x, q.y);
        } else {
            out.line_to(q.x, q.y);
        }
        pen = true;
    }
    out.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonuniform_cubic_trim_preserves_control_points_and_arc_length() {
        let points = [
            Point::ZERO,
            Point::Y * 10.,
            Point::splat(10.),
            Point::X * 10.,
        ];
        let speed = Speed::new(points);
        let length = speed.length(1.);
        assert!((length - 20.).abs() < 1e-9);
        let seg = Segment {
            points,
            speed: Some(speed),
            length,
            first: true,
        };
        let cut = seg.slice(0.296875 * length, 0.703125 * length);
        assert!(cut[0].distance(Point::new(1.5625, 5.625)) < 1e-8);
        assert!((Speed::new(cut).length(1.) - 8.125).abs() < 1e-8);
    }
}

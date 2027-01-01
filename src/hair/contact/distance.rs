//! Minimize distance minus interpolated radii on the closed parameter square.
//! Each face has a closed-form minimum. Include the interior stationary point
//! when the span directions are independent and the taper permits one.
use glam::DVec3;

#[derive(Clone, Copy)]
pub(super) struct Segment {
    pub old: [DVec3; 2],
    pub now: [DVec3; 2],
    pub radius: [f64; 2],
}

impl Segment {
    fn outer_half(self) -> Self {
        let half = |points: [DVec3; 2]| [points[0].lerp(points[1], 0.5), points[1]];
        Self {
            old: half(self.old),
            now: half(self.now),
            radius: [0.5 * (self.radius[0] + self.radius[1]), self.radius[1]],
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Witness {
    pub a: f64,
    pub b: f64,
    pub radius: f64,
    pub delta: DVec3,
    pub gap: f64,
}

impl Witness {
    pub fn separation(&self, a: [DVec3; 2], b: [DVec3; 2]) -> DVec3 {
        a[0].lerp(a[1], self.a) - b[0].lerp(b[1], self.b)
    }
}

fn edge(origin: DVec3, axis: DVec3, taper: f64) -> f64 {
    let length2 = axis.length_squared();
    let denom = length2 - taper * taper;
    if denom <= 0. {
        return if taper >= 0. { 1. } else { 0. };
    }
    let center = -origin.dot(axis) / length2;
    if taper == 0. {
        return center.clamp(0., 1.);
    }
    let height = (origin + axis * center).length();
    (center + taper * height / (length2 * denom).sqrt()).clamp(0., 1.)
}

pub(super) fn closest(a: &Segment, b: &Segment, gap: f64, t: f64) -> Witness {
    let at = |s: &Segment, i: usize| s.old[i].lerp(s.now[i], t);
    let offset = at(a, 0) - at(b, 0);
    let u = at(a, 1) - at(a, 0);
    let v = at(b, 0) - at(b, 1);
    let radius = a.radius[0] + b.radius[0] + gap;
    let da = a.radius[1] - a.radius[0];
    let db = b.radius[1] - b.radius[0];
    let evaluate = |s: f64, r: f64| {
        let delta = offset + u * s + v * r;
        let radius = radius + da * s + db * r;
        Witness {
            a: s,
            b: r,
            radius,
            delta,
            gap: delta.length() - radius,
        }
    };
    // Prefer the free end in a tie between parallel overlapping spans.
    let mut best = evaluate(1., edge(offset + u, v, db));
    let mut test = |s, r| {
        let candidate = evaluate(s, r);
        if candidate.gap < best.gap {
            best = candidate;
        }
    };
    test(edge(offset + v, u, da), 1.);
    test(0., edge(offset, v, db));
    test(edge(offset, u, da), 0.);
    let (uu, uv, vv) = (u.dot(u), u.dot(v), v.dot(v));
    let determinant = u.cross(v).length_squared();
    if determinant > 1e-24 * uu * vv {
        // Stationarity gives G x = -Uᵀ offset + |delta| dr, with
        // G = Uᵀ U, U = [u v]. Solve |delta| in the normal direction.
        let solve = |a, b| {
            (
                (vv * a - uv * b) / determinant,
                (uu * b - uv * a) / determinant,
            )
        };
        let (s, r) = solve(-u.dot(offset), -v.dot(offset));
        let (ds, dr) = solve(da, db);
        let factor = 1. - da * ds - db * dr;
        if factor > 0. {
            let height = (offset + u * s + v * r).length() / factor.sqrt();
            let (x, y) = (s + ds * height, r + dr * height);
            if (0.0..=1.).contains(&x) && (0.0..=1.).contains(&y) {
                test(x, y);
            }
        }
    }
    best
}

/// Return a separating plane and the end-of-substep penetration into it.
/// A plane at positive separation separates *every* pair of material
/// samples. Its four corner distances evolve linearly, giving a lower
/// bound on the first impact time even for moving, tapered segments.
pub(super) fn impact(a: &Segment, b: &Segment, gap: f64) -> Option<(Witness, DVec3, f64, bool)> {
    let end = closest(a, b, gap, 1.);
    let mut speed2: f64 = 0.;
    for i in 0..2 {
        for j in 0..2 {
            let velocity = (a.now[i] - a.old[i]) - (b.now[j] - b.old[j]);
            speed2 = speed2.max(velocity.length_squared());
        }
    }
    if end.gap >= 0. && end.gap * end.gap >= speed2 {
        return None;
    }
    let start = closest(a, b, gap, 0.);
    let epsilon = start.radius * 1e-6;
    let mut hit = start;
    let mut time = 0.;
    if start.gap > epsilon {
        for _ in 0..16 {
            let normal = hit.delta.normalize();
            let mut step = f64::INFINITY;
            for i in 0..2 {
                for j in 0..2 {
                    let origin = a.old[i] - b.old[j];
                    let velocity = (a.now[i] - b.now[j]) - origin;
                    let approach = -velocity.dot(normal);
                    if approach > 0. {
                        let separation =
                            normal.dot(origin + velocity * time) - a.radius[i] - b.radius[j] - gap;
                        step = step.min(separation.max(0.) / approach);
                    }
                }
            }
            time += step;
            if time >= 1. || step == 0. {
                break;
            }
            hit = closest(a, b, gap, time);
            if hit.gap <= epsilon {
                break;
            }
        }
    }
    // A crossing can end completely outside the other fibre. Preserve
    // the incoming side using the material points at first contact.
    // At an exact centreline intersection the residual vector is just
    // round-off in the tangent plane. Prefer a geometric normal there.
    let direction = |delta: DVec3| (delta.length() > epsilon).then(|| delta.normalize());
    if hit.gap <= epsilon
        && let Some(n) = direction(hit.delta)
    {
        let depth = hit.radius - hit.separation(a.now, b.now).dot(n);
        if depth > 0. && (start.gap > epsilon || end.delta.dot(n) <= 0.) {
            return Some((hit, n, depth, true));
        }
    }
    if end.gap >= 0. {
        return None;
    }
    let normal = direction(end.delta)
        .or_else(|| direction(start.delta))
        .or_else(|| {
            (a.now[1] - a.now[0])
                .cross(b.now[1] - b.now[0])
                .try_normalize()
        })
        .or_else(|| {
            (a.now[1] - a.now[0])
                .try_normalize()
                .map(|v| v.any_orthonormal_vector())
        })
        .unwrap_or(DVec3::X);
    Some((end, normal, -end.gap, false))
}

// A tapered pair growing from coincident roots can have its global
// minimum exactly at the two pins. The pins have no inverse mass. Solve
// the outer halves in this case to keep the free spans from collapsing.
pub(super) fn movable_impact(
    a: &Segment,
    b: &Segment,
    gap: f64,
    both_pinned: bool,
) -> Option<(Witness, DVec3, f64, bool)> {
    let result = impact(a, b, gap)?;
    let hit = result.0;
    if !both_pinned || hit.a * hit.a + hit.b * hit.b >= 1e-12 {
        return Some(result);
    }
    let (mut hit, n, depth, swept) = impact(&a.outer_half(), &b.outer_half(), gap)?;
    hit.a = 0.5 + 0.5 * hit.a;
    hit.b = 0.5 + 0.5 * hit.b;
    Some((hit, n, depth, swept))
}

//! Sign predicates use adaptive arithmetic on the exact input f32 values.
//! No scene-scale epsilon is used for orientation or contact.
use super::IntersectionKind;
use glam::{DVec2, DVec3};
use robust::{Coord, Coord3D, orient2d, orient3d};

type Triangle = [DVec3; 3];

fn xy(v: DVec2) -> Coord<f64> {
    Coord { x: v.x, y: v.y }
}
fn xyz(v: DVec3) -> Coord3D<f64> {
    Coord3D {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}
fn orient(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    orient2d(xy(a), xy(b), xy(c))
}
pub(super) fn side([a, b, c]: Triangle, p: DVec3) -> f64 {
    orient3d(xyz(a), xyz(b), xyz(c), xyz(p))
}

fn flatten(p: DVec3, axis: usize) -> DVec2 {
    DVec2::new(p[(axis + 1) % 3], p[(axis + 2) % 3])
}

pub(super) fn normal(t: Triangle) -> DVec3 {
    DVec3::from_array(std::array::from_fn(|axis| {
        let [a, b, c] = t.map(|p| flatten(p, axis));
        orient(a, b, c)
    }))
}

fn same_side(v: [f64; 3]) -> bool {
    v.iter().all(|&d| d > 0.) || v.iter().all(|&d| d < 0.)
}

fn in_triangle([a, b, c]: [DVec2; 3], p: DVec2) -> bool {
    let s = [orient(a, b, p), orient(b, c, p), orient(c, a, p)];
    s.iter().all(|&v| v >= 0.) || s.iter().all(|&v| v <= 0.)
}

fn edges<T: Copy>([a, b, c]: [T; 3]) -> [(T, T); 3] {
    [(a, b), (b, c), (c, a)]
}

fn segments(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> bool {
    let straddles = |p, q, r, s| {
        let x = orient(p, q, r);
        let y = orient(p, q, s);
        (x <= 0. && y >= 0.) || (x >= 0. && y <= 0.)
    };
    a.min(b).cmple(c.max(d)).all()
        && c.min(d).cmple(a.max(b)).all()
        && straddles(a, b, c, d)
        && straddles(c, d, a, b)
}

// Use the exact signs of the separating edge tests. A supporting line
// separates touching boundaries from overlaps of positive area.
fn coplanar(a: Triangle, b: Triangle, common: usize) -> Option<IntersectionKind> {
    let axis = normal(a).abs().max_position();
    let a = a.map(|p| flatten(p, axis));
    let b = b.map(|p| flatten(p, axis));
    let mut contact = false;
    for (u, v) in [(a, b), (b, a)] {
        let sign = orient(u[0], u[1], u[2]).signum();
        for (p, q) in edges(u) {
            let s = v.map(|r| sign * orient(p, q, r));
            if s.iter().all(|&x| x < 0.) {
                return None;
            }
            if s.iter().all(|&x| x <= 0.) {
                contact = true;
            }
        }
    }
    if !contact {
        return Some(IntersectionKind::CoplanarOverlap);
    }
    // When the sole common vertex is already known, an additional
    // contact must include another vertex on the other triangle.
    if common == 0
        || (common == 1
            && [(a, b), (b, a)]
                .iter()
                .any(|&(u, v)| u.iter().any(|&p| !v.contains(&p) && in_triangle(v, p))))
    {
        Some(IntersectionKind::CoplanarContact)
    } else {
        None
    }
}

// Test a closed segment against a triangle without dividing by the
// nearly-zero line/plane denominator of grazing intersections.
fn hits(p: DVec3, q: DVec3, sp: f64, sq: f64, t: Triangle) -> bool {
    if (sp > 0. && sq > 0.) || (sp < 0. && sq < 0.) {
        return false;
    }
    if sp == 0. && sq == 0. {
        let axis = normal(t).abs().max_position();
        let tri = t.map(|v| flatten(v, axis));
        let (a, b) = (flatten(p, axis), flatten(q, axis));
        return in_triangle(tri, a)
            || in_triangle(tri, b)
            || edges(tri).iter().any(|&(c, d)| segments(a, b, c, d));
    }
    let s = edges(t).map(|(a, b)| side([p, q, a], b));
    s.iter().all(|&v| v >= 0.) || s.iter().all(|&v| v <= 0.)
}

pub(crate) fn intersection(a: Triangle, b: Triangle) -> Option<IntersectionKind> {
    let common = a.iter().filter(|p| b.contains(p)).count();
    if common == 3 {
        return Some(IntersectionKind::CoplanarOverlap);
    }
    if common == 2 {
        let r = *b.iter().find(|p| !a.contains(p))?;
        if side(a, r) != 0. {
            return None;
        }
        // Coplanar triangles on opposite sides of a shared edge form a
        // legal neighborhood. Overlapping ones lie on the same side.
        let axis = normal(a).abs().max_position();
        let mut shared = a.iter().copied().filter(|p| b.contains(p));
        let p = flatten(shared.next()?, axis);
        let q = flatten(shared.next()?, axis);
        let s = flatten(*a.iter().find(|p| !b.contains(p))?, axis);
        return (orient(p, q, s).signum() == orient(p, q, flatten(r, axis)).signum())
            .then_some(IntersectionKind::CoplanarOverlap);
    }
    let sa = a.map(|p| side(b, p));
    if same_side(sa) {
        return None;
    }
    if sa == [0.; 3] {
        return coplanar(a, b, common);
    }
    let sb = b.map(|p| side(a, p));
    if same_side(sb) {
        return None;
    }
    for (from, to, signs) in [(a, b, sa), (b, a, sb)] {
        for i in 0..3 {
            let j = (i + 1) % 3;
            // Any overlap beyond a common vertex reaches an opposite edge.
            if common == 1 && (to.contains(&from[i]) || to.contains(&from[j])) {
                continue;
            }
            if hits(from[i], from[j], signs[i], signs[j], to) {
                return Some(IntersectionKind::NonCoplanar);
            }
        }
    }
    None
}

// Parity ray in +X. A half-open ownership rule in the YZ projection
// counts a shared edge exactly once on a through-crossing. At a tangent
// both projected faces contribute identically and cancel modulo two.
pub(super) fn crosses_ray(t: Triangle, p: DVec3) -> bool {
    let mut tri = t.map(|v| flatten(v, 0));
    let det = orient(tri[0], tri[1], tri[2]);
    if det == 0. {
        return false;
    }
    if det < 0. {
        tri.swap(1, 2);
    }
    let q = flatten(p, 0);
    for (a, b) in edges(tri) {
        let s = orient(a, b, q);
        if s < 0. || (s == 0. && !(b.y > a.y || (b.y == a.y && b.x < a.x))) {
            return false;
        }
    }
    side(t, p) * det.signum() > 0.
}

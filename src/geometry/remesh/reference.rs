//! Closest points on immutable source patches. Projection remains local to
//! each chart, including separate, closely spaced shells.
use super::{Attributes, DVec3, GeometryError, Invalid, Surface};
use crate::geometry::validate::TriangleTree;

pub(super) struct Reference<'a> {
    surface: &'a Surface,
    patches: Vec<TriangleTree>,
}

impl<'a> Reference<'a> {
    pub fn new(surface: &'a Surface) -> Self {
        let mut groups = vec![Vec::new(); surface.patches];
        for (i, face) in surface.faces.iter().enumerate() {
            groups[face.patch].push(i);
        }
        let patches = groups
            .into_iter()
            .map(|group| {
                TriangleTree::new(group.into_iter().map(|i| {
                    let p = surface.faces[i].points(surface);
                    (i, p.map(|v| v.as_vec3()))
                }))
            })
            .collect();
        Self { surface, patches }
    }

    fn sample(&self, p: DVec3, patch: usize) -> Result<(usize, DVec3, DVec3), GeometryError> {
        self.patches[patch]
            .nearest(p, |i| {
                let [a, b, c] = self.surface.faces[i].points(self.surface);
                let w = closest(p, [a, b, c]);
                let q = a + (b - a) * w.y + (c - a) * w.z;
                (q.distance_squared(p), (i, q, w))
            })
            .ok_or(Invalid("lost a reference surface patch"))
    }

    pub fn project(&self, p: DVec3, patch: usize) -> Result<(DVec3, Attributes), GeometryError> {
        let (i, q, w) = self.sample(p, patch)?;
        let attrs = self.surface.faces[i].corners.map(|c| c.attr);
        // Keep the search bounds and all subsequent geometric predicates
        // consistent with the final single precision mesh.
        Ok((q.as_vec3().as_dvec3(), Attributes::blend(attrs, w)))
    }

    pub fn deviation(&self, surface: &Surface) -> Result<f64, GeometryError> {
        let mut max = 0.0_f64;
        for face in &surface.faces {
            let [a, b, c] = face.points(surface);
            for p in [
                a,
                b,
                c,
                (a + b) * 0.5,
                (b + c) * 0.5,
                (c + a) * 0.5,
                (a + b + c) / 3.,
            ] {
                let (_, q, _) = self.sample(p, face.patch)?;
                max = max.max(p.distance_squared(q));
            }
        }
        Ok(max.sqrt())
    }
}

// Return barycentric coordinates for the closest point in the closed
// triangle. Inside the projected face this is the plane projection.
// Outside, take the closest of the three clamped edge projections.
fn closest(p: DVec3, [a, b, c]: [DVec3; 3]) -> DVec3 {
    let normal = (b - a).cross(c - a);
    let w = (p - a).cross(c - a).dot(normal);
    let v = (b - a).cross(p - a).dot(normal);
    let det = normal.length_squared();
    if w >= 0. && v >= 0. && w + v <= det {
        return DVec3::new(det - w - v, w, v) / det;
    }
    let mut best = f64::INFINITY;
    let mut bary = DVec3::ZERO;
    let basis = [DVec3::X, DVec3::Y, DVec3::Z];
    for (i, (x, y)) in [(a, b), (b, c), (c, a)].into_iter().enumerate() {
        let edge = y - x;
        let t = ((p - x).dot(edge) / edge.length_squared()).clamp(0., 1.);
        let d = (x + edge * t).distance_squared(p);
        if d < best {
            best = d;
            bary = basis[i].lerp(basis[(i + 1) % 3], t);
        }
    }
    bary
}

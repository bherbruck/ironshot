//! Optional edge-normal filter. Index true creases separately so the
//! filter crosses planar triangulation seams and costs nothing when off.

use super::*;
use std::collections::hash_map::Entry;

#[derive(Clone, Copy)]
pub(super) struct Bevel {
    radius: f32,
    cosine: f32,
}

pub(super) struct Crease {
    start: Vec3,
    edge: Vec3,
    scale: f32,
    left: Vec3,
    right: Vec3,
}

impl Bvh {
    /// Round shading normals across manifold edges no sharper than
    /// `max_angle` radians. The blend extends `radius` object-space units
    /// from each edge. Set either value to zero to disable the effect.
    /// Silhouettes, picking, visibility and refraction boundaries stay exact.
    /// Use this cache with [`crate::PathTracer::prepare_cached`].
    pub fn set_bevel(&mut self, radius: f32, max_angle: f32) {
        self.bevel = (radius.is_finite() && radius > 0. && max_angle.is_finite() && max_angle > 0.)
            .then(|| Bevel {
                radius,
                cosine: max_angle.min(std::f32::consts::PI).cos(),
            });
        self.sync_edges();
    }

    pub(super) fn sync_edges(&mut self) {
        let mut shared = HashMap::new();
        for part in &mut self.placements {
            if self.bevel.is_some() && part.geometry.is_some() {
                let edges = shared.entry(Arc::as_ptr(&part.mesh)).or_insert_with(|| {
                    part.edges
                        .clone()
                        .unwrap_or_else(|| Arc::new(creases(&part.mesh)))
                });
                part.edges = Some(Arc::clone(edges));
            } else {
                part.edges = None;
            }
        }
    }
}

// Key by position to capture split normals, including separate cap rings.
fn point_key(p: Vec3) -> [u32; 3] {
    p.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() })
}

fn creases(mesh: &Mesh) -> Tree<Crease> {
    let mut pairs = HashMap::new();
    let mut edges = Vec::new();
    for tri in mesh.indices() {
        let [a, b, c] = tri.map(|i| mesh.positions()[i as usize]);
        let Some(n) = (b - a).cross(c - a).try_normalize() else {
            continue;
        };
        for (start, end) in [(a, b), (b, c), (c, a)] {
            let p = point_key(start);
            let q = point_key(end);
            let key = (p.min(q), p.max(q));
            match pairs.entry(key) {
                Entry::Vacant(e) => {
                    e.insert((Some(p < q), n, None));
                }
                Entry::Occupied(mut e) => {
                    let (forward, other, found) = e.get_mut();
                    if let Some(i) = found.take() {
                        // Non-manifold: discard a previously matched pair.
                        edges[i] = None;
                    } else if forward.take() == Some(p > q) && other.dot(n).abs() < 0.99999 {
                        *found = Some(edges.len());
                        let edge = end - start;
                        edges.push(Some(Crease {
                            start,
                            edge,
                            scale: edge.length_squared().recip(),
                            left: *other,
                            right: n,
                        }));
                    }
                }
            }
        }
    }
    let edges: Vec<_> = edges.into_iter().flatten().collect();
    let bounds = edges
        .iter()
        .map(|e| Bounds {
            lo: e.start.min(e.start + e.edge),
            hi: e.start.max(e.start + e.edge),
        })
        .collect();
    Tree::new(edges, bounds)
}

impl Bevel {
    pub(super) fn shade(self, part: &Placement, hit: &Hit, base: Vec3) -> Vec3 {
        let Some(edges) = &part.edges else {
            return base;
        };
        let [a, b, c] = part.mesh.indices()[hit.face].map(|i| part.mesh.positions()[i as usize]);
        let face = (b - a).cross(c - a).normalize();
        let p = a * hit.weights.x + b * hit.weights.y + c * hit.weights.z;
        let mut normal = base;
        edges.near(p, self.radius, |edge| {
            if edge.left.dot(edge.right) + 1e-6 < self.cosine {
                return;
            }
            let other = if face.dot(edge.left) > 0.99999 {
                edge.right
            } else if face.dot(edge.right) > 0.99999 {
                edge.left
            } else {
                return;
            };
            let d = p - edge.start;
            // Nearby parallel plates must not affect one another.
            if d.dot(face).abs() > 32. * f32::EPSILON * (p.abs().max_element() + edge.edge.length())
            {
                return;
            }
            let t = (d.dot(edge.edge) * edge.scale).clamp(0., 1.);
            let distance = (d - t * edge.edge).length();
            let weight = (1. - distance / self.radius).max(0.);
            normal += other * (weight * weight);
        });
        normal
    }
}

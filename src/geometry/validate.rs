//! Geometry checks after rounding a model to its f32 render positions.
use super::{GeometryError, Invalid, Mesh, Vec3};
use glam::DVec3;

/// Check that a mesh is closed, consistently wound and free of triangle
/// intersections. Vertices on UV and normal seams are welded by exact
/// position. Separate shells may coexist, but may not touch. Callers are
/// responsible for material containment, global orientation and minimum
/// printable wall thickness.
pub fn validate_solid(mesh: &Mesh) -> Result<(), GeometryError> {
    super::bevel::validate_topology(mesh)?;
    check_intersections(mesh)
}

#[derive(Clone, Copy)]
struct Bounds {
    min: Vec3,
    max: Vec3,
}

impl Bounds {
    fn overlaps(self, other: Self) -> bool {
        self.min.cmple(other.max).all() && other.min.cmple(self.max).all()
    }
}

struct Triangle {
    index: usize,
    bounds: Bounds,
}

struct Node {
    bounds: Bounds,
    start: usize,
    count: usize,
    skip: usize,
}

const LEAF: usize = 8;

// Store the tree in preorder. A miss skips the entire subtree, without
// allocating a separate traversal stack for every triangle query.
fn partition(tris: &mut [Triangle], start: usize, nodes: &mut Vec<Node>) {
    let mut bounds = tris[0].bounds;
    for t in &tris[1..] {
        bounds.min = bounds.min.min(t.bounds.min);
        bounds.max = bounds.max.max(t.bounds.max);
    }
    let here = nodes.len();
    nodes.push(Node {
        bounds,
        start,
        count: tris.len(),
        skip: 0,
    });
    if tris.len() > LEAF {
        let dim = (bounds.max - bounds.min).max_position();
        let center = |t: &Triangle| t.bounds.min[dim] * 0.5 + t.bounds.max[dim] * 0.5;
        let mid = tris.len() / 2;
        tris.select_nth_unstable_by(mid, |a, b| {
            center(a).total_cmp(&center(b)).then(a.index.cmp(&b.index))
        });
        let (left, right) = tris.split_at_mut(mid);
        partition(left, start, nodes);
        partition(right, start + mid, nodes);
    }
    nodes[here].skip = nodes.len();
}

/// Shared spatial index for surface checks and reference projections.
pub(super) struct TriangleTree {
    tris: Vec<Triangle>,
    nodes: Vec<Node>,
}

impl TriangleTree {
    pub fn new(items: impl Iterator<Item = (usize, [Vec3; 3])>) -> Self {
        let mut tris: Vec<_> = items
            .map(|(index, [a, b, c])| Triangle {
                index,
                bounds: Bounds {
                    min: a.min(b).min(c),
                    max: a.max(b).max(c),
                },
            })
            .collect();
        let mut nodes = Vec::new();
        if !tris.is_empty() {
            partition(&mut tris, 0, &mut nodes);
        }
        Self { tris, nodes }
    }

    pub fn nearest<T>(&self, p: DVec3, mut sample: impl FnMut(usize) -> (f64, T)) -> Option<T> {
        let mut best = (f64::INFINITY, None);
        if !self.nodes.is_empty() {
            self.visit(0, p, &mut sample, &mut best);
        }
        best.1
    }

    // Visit the closer child first. Median splitting limits recursion to
    // logarithmic depth, even on highly anisotropic CAD triangulations.
    fn visit<T>(
        &self,
        i: usize,
        p: DVec3,
        sample: &mut impl FnMut(usize) -> (f64, T),
        best: &mut (f64, Option<T>),
    ) {
        let node = &self.nodes[i];
        if node.count <= LEAF {
            for tri in &self.tris[node.start..node.start + node.count] {
                let (d, value) = sample(tri.index);
                if d < best.0 {
                    *best = (d, Some(value));
                }
            }
            return;
        }
        let mut children = [i + 1, self.nodes[i + 1].skip].map(|j| {
            let b = self.nodes[j].bounds;
            (
                j,
                p.distance_squared(p.clamp(b.min.as_dvec3(), b.max.as_dvec3())),
            )
        });
        if children[0].1 > children[1].1 {
            children.swap(0, 1);
        }
        for (child, d) in children {
            if d < best.0 {
                self.visit(child, p, sample, best);
            }
        }
    }
}

pub(super) fn check_intersections(mesh: &Mesh) -> Result<(), GeometryError> {
    let points = |index: usize| mesh.indices()[index].map(|i| mesh.positions()[i as usize]);
    let TriangleTree { tris, nodes } =
        TriangleTree::new((0..mesh.indices().len()).map(|i| (i, points(i))));
    for (i, tri) in tris.iter().enumerate() {
        let a = points(tri.index).map(|p| p.as_dvec3());
        let mut j = 0;
        while j < nodes.len() {
            let node = &nodes[j];
            let end = node.start + node.count;
            if end <= i + 1 || !tri.bounds.overlaps(node.bounds) {
                j = node.skip;
                continue;
            }
            if node.count <= LEAF {
                for other in &tris[node.start.max(i + 1)..end] {
                    if tri.bounds.overlaps(other.bounds)
                        && intersects(a, points(other.index).map(|p| p.as_dvec3()))
                    {
                        return Err(Invalid("nonadjacent triangles touch or intersect"));
                    }
                }
            }
            j += 1;
        }
    }
    Ok(())
}

/// A genuine shared edge or vertex is legal. When only one vertex is
/// shared, any further overlap must reach one of the two opposite edges.
fn intersects(a: [DVec3; 3], b: [DVec3; 3]) -> bool {
    let mut shared = [DVec3::ZERO; 3];
    let mut n = 0;
    for p in a {
        if b.contains(&p) {
            shared[n] = p;
            n += 1;
        }
    }
    match n {
        0 => overlap(a, b),
        1 => {
            let opposite = |mut p: [DVec3; 3]| {
                let i = p.iter().position(|&q| q == shared[0]).unwrap();
                p[i] = p[(i + 1) % 3];
                p
            };
            overlap(opposite(a), b) || overlap(opposite(b), a)
        }
        2 => {
            let [p, q, _] = shared;
            let third = |t: [DVec3; 3]| t.into_iter().find(|&v| v != p && v != q).unwrap() - p;
            let u = third(a);
            let v = third(b);
            let normal = (q - p).cross(u);
            // Coplanar triangles must lie on opposite sides of their edge.
            normal.dot((q - p).cross(v)) > 0.
                && normal.dot(v).abs() <= 64. * f64::EPSILON * normal.length() * v.length()
        }
        _ => true,
    }
}

// Separating-axis test for two triangles, or one segment and a triangle.
// In-plane edge normals cover the coplanar case. Centering the projections
// keeps translation out of the tolerance.
fn overlap(a: [DVec3; 3], b: [DVec3; 3]) -> bool {
    let origin = a[0];
    let a = a.map(|p| p - origin);
    let b = b.map(|p| p - origin);
    let scale = a.iter().chain(&b).fold(DVec3::ZERO, |s, p| s.max(p.abs()));
    let separated = |axis: DVec3| {
        let bounds = |t: [DVec3; 3]| {
            let [x, y, z] = t.map(|p| p.dot(axis));
            (x.min(y).min(z), x.max(y).max(z))
        };
        let (lo, hi) = bounds(a);
        let (p, q) = bounds(b);
        let eps = 64. * f64::EPSILON * axis.abs().dot(scale);
        hi + eps < p || q + eps < lo
    };
    let edges = |[p, q, r]: [DVec3; 3]| [q - p, r - q, p - r];
    let ea = edges(a);
    let eb = edges(b);
    let na = ea[0].cross(ea[1]);
    let nb = eb[0].cross(eb[1]);
    if separated(na) || separated(nb) {
        return false;
    }
    for v in ea {
        if separated(v.cross(nb)) {
            return false;
        }
        for w in eb {
            if separated(v.cross(w)) {
                return false;
            }
        }
    }
    !eb.iter().any(|&w| separated(w.cross(nb)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{DVec3 as V, dvec3};

    #[test]
    fn shared_features_may_not_hide_overlaps() {
        let a = [V::ZERO, V::X, V::Y];
        assert!(!intersects(a, [V::ZERO, V::X, -V::Y]));
        assert!(intersects(a, [V::ZERO, V::X, V::Y * 0.25]));
        assert!(!intersects(a, [V::ZERO, V::X, V::Z]));
        assert!(intersects(
            a,
            [V::ZERO, dvec3(0.1, 0.1, -1.), dvec3(0.2, 0.1, 1.)]
        ));
        assert!(!intersects(a, [V::ZERO, -V::X, -V::Y]));
        assert!(!intersects(a, [V::ZERO, V::Z, -V::Y]));
        assert!(intersects(
            a,
            [
                dvec3(0.1, 0.2, 0.),
                dvec3(0.2, 0.1, 0.),
                dvec3(0.1, 0.1, 0.)
            ]
        ));
        assert!(intersects(
            a,
            [dvec3(0.2, 0.2, -1.), dvec3(0.2, 0.2, 1.), V::ONE]
        ));
    }
}

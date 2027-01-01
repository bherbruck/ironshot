//! Geometry checks after rounding a model to its f32 render positions.
use super::{GeometryError, Invalid, Mesh, Vec3};
use glam::DVec3;

/// Check that a mesh is closed, consistently wound and free of triangle
/// intersections. Vertices on UV and normal seams are welded by exact
/// position. Separate shells may coexist, but may not touch. For material
/// containment, global orientation and sampled wall thickness, see
/// [`inspect_mesh_with_walls`](super::inspect_mesh_with_walls).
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

impl TriangleTree {
    /// Visit nearer children first to avoid scanning a stack of disjoint
    /// shells behind the first wall. The bounds test returns infinity on
    /// a miss. Each primitive test returns the best hit distance so far.
    pub fn first_hit(
        &self,
        nodes_left: &mut usize,
        entry: impl Fn(Vec3, Vec3) -> f64,
        mut visit: impl FnMut(usize) -> Result<f64, GeometryError>,
    ) -> Result<(), GeometryError> {
        if !self.nodes.is_empty() {
            self.visit_ray(0, nodes_left, &entry, &mut visit, f64::INFINITY)?;
        }
        Ok(())
    }

    // Median splits bound the recursion depth by the number of bits in usize.
    fn visit_ray(
        &self,
        i: usize,
        nodes_left: &mut usize,
        entry: &impl Fn(Vec3, Vec3) -> f64,
        visit: &mut impl FnMut(usize) -> Result<f64, GeometryError>,
        mut best: f64,
    ) -> Result<f64, GeometryError> {
        *nodes_left = nodes_left
            .checked_sub(1)
            .ok_or(Invalid("ray hierarchy traversal budget exceeded"))?;
        let node = &self.nodes[i];
        if node.count <= LEAF {
            for tri in &self.tris[node.start..node.start + node.count] {
                let d = entry(tri.bounds.min, tri.bounds.max);
                if d.is_finite() && d <= best {
                    best = visit(tri.index)?;
                }
            }
            return Ok(best);
        }
        let mut children = [i + 1, self.nodes[i + 1].skip].map(|j| {
            let b = self.nodes[j].bounds;
            (j, entry(b.min, b.max))
        });
        if children[0].1 > children[1].1 {
            children.swap(0, 1);
        }
        for (child, d) in children {
            if d.is_finite() && d <= best {
                best = self.visit_ray(child, nodes_left, entry, visit, best)?;
            }
        }
        Ok(best)
    }

    /// Visit each overlapping AABB pair once, with an explicit work limit
    /// for scenes containing many long straddling bounds.
    pub fn pairs(
        &self,
        mut nodes_left: usize,
        mut visit: impl FnMut(usize, usize) -> Result<(), GeometryError>,
    ) -> Result<(), GeometryError> {
        for (i, tri) in self.tris.iter().enumerate() {
            let mut j = 0;
            while j < self.nodes.len() {
                nodes_left = nodes_left
                    .checked_sub(1)
                    .ok_or(Invalid("triangle hierarchy traversal budget exceeded"))?;
                let node = &self.nodes[j];
                let end = node.start + node.count;
                if end <= i + 1 || !tri.bounds.overlaps(node.bounds) {
                    j = node.skip;
                    continue;
                }
                if node.count <= LEAF {
                    for other in &self.tris[node.start.max(i + 1)..end] {
                        if tri.bounds.overlaps(other.bounds) {
                            visit(tri.index, other.index)?;
                        }
                    }
                }
                j += 1;
            }
        }
        Ok(())
    }

    pub fn query(
        &self,
        nodes_left: &mut usize,
        mut overlaps: impl FnMut(Vec3, Vec3) -> bool,
        mut visit: impl FnMut(usize) -> Result<(), GeometryError>,
    ) -> Result<(), GeometryError> {
        let mut j = 0;
        while j < self.nodes.len() {
            *nodes_left = nodes_left
                .checked_sub(1)
                .ok_or(Invalid("triangle hierarchy traversal budget exceeded"))?;
            let node = &self.nodes[j];
            if !overlaps(node.bounds.min, node.bounds.max) {
                j = node.skip;
                continue;
            }
            if node.count <= LEAF {
                for t in &self.tris[node.start..node.start + node.count] {
                    if overlaps(t.bounds.min, t.bounds.max) {
                        visit(t.index)?;
                    }
                }
            }
            j += 1;
        }
        Ok(())
    }
}

pub(super) fn check_intersections(mesh: &Mesh) -> Result<(), GeometryError> {
    let points = |index: usize| mesh.indices()[index].map(|i| mesh.positions()[i as usize]);
    let tree = TriangleTree::new((0..mesh.indices().len()).map(|i| (i, points(i))));
    tree.pairs(usize::MAX, |i, j| {
        if intersects(
            points(i).map(|p| p.as_dvec3()),
            points(j).map(|p| p.as_dvec3()),
        ) {
            return Err(Invalid("nonadjacent triangles touch or intersect"));
        }
        Ok(())
    })
}

fn intersects(a: [DVec3; 3], b: [DVec3; 3]) -> bool {
    super::inspection::predicates::intersection(a, b).is_some()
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

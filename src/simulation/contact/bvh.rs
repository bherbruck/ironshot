//! Deterministic median-split triangle BVH with stackless traversal.
use super::{BTreeSet, DVec3, Mesh, Motion, SimulationError, ccd};

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    lo: DVec3,
    hi: DVec3,
}

impl Bounds {
    pub fn swept<const N: usize>(points: [Motion; N]) -> Self {
        let mut result = Self {
            lo: DVec3::splat(f64::INFINITY),
            hi: DVec3::splat(f64::NEG_INFINITY),
        };
        for v in points {
            result.lo = result.lo.min(v.start).min(v.end);
            result.hi = result.hi.max(v.start).max(v.end);
        }
        result
    }

    pub fn pad(mut self, radius: f64) -> Self {
        self.lo -= DVec3::splat(radius);
        self.hi += DVec3::splat(radius);
        self
    }

    pub fn tolerance(self) -> f64 {
        // Leave room for rounding a corrected position to f32.
        (self.lo.abs().max(self.hi.abs()).max_element() * f64::from(f32::EPSILON) * 2.).max(1e-10)
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.lo.cmple(other.hi).all() && self.hi.cmpge(other.lo).all()
    }

    fn union(self, other: Self) -> Self {
        Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }
}

struct Node {
    bounds: Bounds,
    face: Option<usize>,
    skip: usize,
}

pub(super) struct Face {
    pub ids: [usize; 3],
    // Ownership flags ensure each shared feature gets a single test.
    pub vertices: [bool; 3],
    pub edges: [bool; 3],
}

pub(super) struct Tree {
    nodes: Vec<Node>,
    faces: Vec<Face>,
}

impl Tree {
    pub fn new(mesh: &Mesh, vertices: &[Motion]) -> Self {
        let mut seen = vec![false; vertices.len()];
        let mut edges = BTreeSet::new();
        let mut faces = Vec::with_capacity(mesh.indices().len());
        let mut boxes = Vec::with_capacity(faces.capacity());
        for tri in mesh.indices() {
            let ids = tri.map(|i| i as usize);
            let vertices_owned = ids.map(|i| !std::mem::replace(&mut seen[i], true));
            let owned = [0, 1, 2].map(|i| {
                let (a, b) = (ids[i], ids[(i + 1) % 3]);
                a != b && edges.insert([a.min(b), a.max(b)])
            });
            boxes.push(Bounds::swept(ids.map(|i| vertices[i])));
            faces.push(Face {
                ids,
                vertices: vertices_owned,
                edges: owned,
            });
        }
        let mut nodes = Vec::new();
        build(
            &mut nodes,
            &boxes,
            &mut (0..faces.len()).collect::<Vec<_>>(),
        );
        Self { nodes, faces }
    }

    pub fn refit(&mut self, vertices: &[Motion]) {
        for i in (0..self.nodes.len()).rev() {
            self.nodes[i].bounds = if let Some(id) = self.nodes[i].face {
                Bounds::swept(self.faces[id].ids.map(|i| vertices[i]))
            } else {
                let left = &self.nodes[i + 1];
                left.bounds.union(self.nodes[left.skip].bounds)
            };
        }
    }

    pub fn visit(
        &self,
        query: Bounds,
        mut callback: impl FnMut(&Face) -> Result<(), SimulationError>,
    ) -> Result<(), SimulationError> {
        let mut cursor = 0;
        while let Some(node) = self.nodes.get(cursor) {
            if !node.bounds.overlaps(query) {
                cursor = node.skip;
                continue;
            }
            cursor += 1;
            if let Some(id) = node.face {
                callback(&self.faces[id])?;
            }
        }
        Ok(())
    }

    /// At initialization, points behind the nearest oriented boundary of
    /// a closed solid are repaired without injecting velocity.
    pub fn recover(&self, p: DVec3, vertices: &[Motion], radius: f64) -> Option<DVec3> {
        let bounds = self.nodes[0].bounds;
        if p.clamp(bounds.lo, bounds.hi) != p {
            return None;
        }
        let mut best = f64::INFINITY;
        let mut alignment = 0_f64;
        let mut result = None;
        let mut cursor = 0;
        while let Some(node) = self.nodes.get(cursor) {
            if p.distance_squared(p.clamp(node.bounds.lo, node.bounds.hi)) > best {
                cursor = node.skip;
                continue;
            }
            cursor += 1;
            let Some(id) = node.face else { continue };
            let tri = self.faces[id].ids.map(|i| vertices[i].start);
            let [a, b, c] = tri;
            let Some(n) = (b - a).cross(c - a).try_normalize() else {
                continue;
            };
            let point = ccd::blend(tri, ccd::closest(p, tri));
            let delta = p - point;
            let d = delta.length_squared();
            let dot = n.dot(delta);
            if d < best || (d == best && dot.abs() > alignment) {
                best = d;
                alignment = dot.abs();
                result = (dot < 0.).then(|| point - delta.normalize_or(-n) * radius);
            }
        }
        result
    }
}

fn build(nodes: &mut Vec<Node>, boxes: &[Bounds], order: &mut [usize]) {
    let bounds = order[1..]
        .iter()
        .fold(boxes[order[0]], |a, &i| a.union(boxes[i]));
    let id = nodes.len();
    nodes.push(Node {
        bounds,
        face: (order.len() == 1).then_some(order[0]),
        skip: id + 1,
    });
    if order.len() > 1 {
        let axis = (bounds.hi - bounds.lo).max_position();
        let center = |i: usize| boxes[i].lo[axis] + boxes[i].hi[axis];
        let mid = order.len() / 2;
        order.select_nth_unstable_by(mid, |&i, &j| {
            center(i).total_cmp(&center(j)).then(i.cmp(&j))
        });
        let (left, right) = order.split_at_mut(mid);
        build(nodes, boxes, left);
        build(nodes, boxes, right);
        nodes[id].skip = nodes.len();
    }
}

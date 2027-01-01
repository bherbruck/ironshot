//! Immutable local-space triangle hierarchy. Querying in the body's
//! coordinates lets all instances share the same acceleration structure.
use super::{DVec3, HashMap, RigidError, ccd};

#[derive(Debug, Clone, Copy)]
pub(super) struct Region {
    lo: DVec3,
    hi: DVec3,
}

impl Region {
    pub fn around<const N: usize>(points: [DVec3; N], margin: f64) -> Self {
        let lo = points
            .iter()
            .copied()
            .fold(DVec3::splat(f64::INFINITY), DVec3::min);
        let hi = points
            .iter()
            .copied()
            .fold(DVec3::splat(f64::NEG_INFINITY), DVec3::max);
        Self {
            lo: lo - DVec3::splat(margin),
            hi: hi + DVec3::splat(margin),
        }
    }
    fn overlaps(self, other: Self) -> bool {
        self.lo.cmple(other.hi).all() && self.hi.cmpge(other.lo).all()
    }
    fn distance(self, p: DVec3) -> f64 {
        p.distance_squared(p.clamp(self.lo, self.hi))
    }
}

#[derive(Debug)]
struct Node {
    region: Region,
    face: Option<usize>,
    skip: usize,
}

#[derive(Debug)]
pub(super) struct Triangle {
    pub ids: [usize; 3],
    pub normal: DVec3,
    pub ridges: [bool; 3],
    pub edge_normals: [DVec3; 3],
}

#[derive(Debug)]
pub(super) struct Boundary {
    pub points: Vec<DVec3>,
    pub edges: Vec<([usize; 2], DVec3)>,
    normals: Vec<DVec3>,
    pub faces: Vec<Triangle>,
    nodes: Vec<Node>,
}

pub(super) struct Nearest {
    pub position: DVec3,
    pub normal: DVec3,
    pub distance: f64,
}

impl Boundary {
    pub fn new(points: Vec<DVec3>, indices: Vec<[usize; 3]>) -> Result<Self, RigidError> {
        let mut map = HashMap::new();
        let mut normals = vec![DVec3::ZERO; points.len()];
        let mut faces = Vec::with_capacity(indices.len());
        let mut regions = Vec::with_capacity(indices.len());
        for (face, ids) in indices.into_iter().enumerate() {
            let tri = ids.map(|i| points[i]);
            let [a, b, c] = tri;
            let normal = (b - a)
                .cross(c - a)
                .try_normalize()
                .ok_or(RigidError::Mesh)?;
            for i in 0..3 {
                if map.insert([ids[i], ids[(i + 1) % 3]], face).is_some() {
                    return Err(RigidError::Mesh);
                }
                let u = tri[(i + 1) % 3] - tri[i];
                let v = tri[(i + 2) % 3] - tri[i];
                let angle = u.cross(v).length().atan2(u.dot(v));
                normals[ids[i]] += angle * normal;
            }
            faces.push(Triangle {
                ids,
                normal,
                ridges: [false; 3],
                edge_normals: [normal; 3],
            });
            regions.push(Region::around(tri, 0.));
        }
        for normal in &mut normals {
            *normal = normal.try_normalize().ok_or(RigidError::Mesh)?;
        }
        let mut edges = Vec::new();
        for i in 0..faces.len() {
            for k in 0..3 {
                let a = faces[i].ids[k];
                let b = faces[i].ids[(k + 1) % 3];
                let &j = map.get(&[b, a]).ok_or(RigidError::Mesh)?;
                let n = faces[i].normal;
                let m = faces[j].normal;
                faces[i].edge_normals[k] = (n + m).try_normalize().ok_or(RigidError::Mesh)?;
                // Do not let a coplanar tessellation diagonal act as a ridge.
                if j > i && n.distance_squared(m) > 1e-10 {
                    faces[i].ridges[k] = true;
                    edges.push(([a, b], faces[i].edge_normals[k]));
                }
            }
        }
        let mut nodes = Vec::new();
        build(
            &mut nodes,
            &regions,
            &mut (0..faces.len()).collect::<Vec<_>>(),
        );
        Ok(Self {
            points,
            edges,
            normals,
            faces,
            nodes,
        })
    }

    pub fn visit(
        &self,
        query: Region,
        budget: &mut usize,
        mut visit: impl FnMut(&Triangle, [DVec3; 3]),
    ) -> Result<(), RigidError> {
        let mut index = 0;
        while let Some(node) = self.nodes.get(index) {
            if !query.overlaps(node.region) {
                index = node.skip;
                continue;
            }
            index += 1;
            if let Some(face) = node.face {
                *budget = budget.checked_sub(1).ok_or(RigidError::MeshBudget)?;
                let tri = &self.faces[face];
                visit(tri, tri.ids.map(|i| self.points[i]));
            }
        }
        Ok(())
    }

    /// Use angle-weighted vertex normals and the two incident normals on
    /// an edge to sign the shortest distance even at a welded crease.
    pub fn nearest(
        &self,
        p: DVec3,
        r: f64,
        budget: &mut usize,
    ) -> Result<Option<Nearest>, RigidError> {
        if self.nodes[0].region.distance(p) > r * r {
            return Ok(None);
        }
        let mut best = f64::INFINITY;
        let mut result = None;
        let mut index = 0;
        while let Some(node) = self.nodes.get(index) {
            if node.region.distance(p) > best {
                index = node.skip;
                continue;
            }
            index += 1;
            let Some(id) = node.face else { continue };
            *budget = budget.checked_sub(1).ok_or(RigidError::MeshBudget)?;
            let face = &self.faces[id];
            let tri = face.ids.map(|i| self.points[i]);
            let w = ccd::closest(p, tri);
            let position = ccd::blend(tri, w);
            let delta = p - position;
            let squared = delta.length_squared();
            if squared >= best {
                continue;
            }
            best = squared;
            let major = w.max_position();
            let minor = w.min_position();
            let outward = if w[major] > 1. - 1e-9 {
                self.normals[face.ids[major]]
            } else if w[minor] < 1e-9 {
                face.edge_normals[(minor + 1) % 3]
            } else {
                face.normal
            };
            let sign = if delta.dot(outward) < 0. { -1. } else { 1. };
            let distance = sign * squared.sqrt();
            let normal = if squared > 1e-24 {
                delta / distance
            } else {
                outward
            };
            result = Some(Nearest {
                position,
                normal,
                distance,
            });
        }
        Ok(result.filter(|p| p.distance <= r))
    }
}

fn build(nodes: &mut Vec<Node>, regions: &[Region], order: &mut [usize]) {
    let region = order[1..].iter().fold(regions[order[0]], |b, &i| Region {
        lo: b.lo.min(regions[i].lo),
        hi: b.hi.max(regions[i].hi),
    });
    let id = nodes.len();
    nodes.push(Node {
        region,
        face: (order.len() == 1).then_some(order[0]),
        skip: id + 1,
    });
    if order.len() > 1 {
        let axis = (region.hi - region.lo).max_position();
        let center = |id: usize| regions[id].lo[axis] + regions[id].hi[axis];
        let mid = order.len() / 2;
        order.select_nth_unstable_by(mid, |&i, &j| {
            center(i).total_cmp(&center(j)).then(i.cmp(&j))
        });
        let (a, b) = order.split_at_mut(mid);
        build(nodes, regions, a);
        build(nodes, regions, b);
        nodes[id].skip = nodes.len();
    }
}

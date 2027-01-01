//! Local edits. Every phase works from a deterministic adjacency snapshot.
use super::{
    Attributes, Corner, DVec3, Face, GeometryError, HashMap, HashSet, Invalid, Reference,
    RemeshOptions, Surface, Topology, Vec3, check_grid, edge, normal,
};
use crate::geometry::refine::split_triangle;

const LONG: f64 = 4. / 3.;
const SHORT: f64 = 4. / 5.;

fn length(field: &impl Fn(Vec3) -> f32, p: DVec3) -> Result<f64, GeometryError> {
    let value = field(p.as_vec3());
    if value.is_finite() && value > 0. {
        Ok(f64::from(value))
    } else {
        Err(Invalid("remesh target lengths must be finite and positive"))
    }
}

// Mean ratio, proportional to the area divided by the sum of squared
// edge lengths. It reaches one for an equilateral triangle.
fn quality([a, b, c]: [DVec3; 3]) -> f64 {
    let sum = a.distance_squared(b) + b.distance_squared(c) + c.distance_squared(a);
    12f64.sqrt() * (b - a).cross(c - a).length() / sum
}

// Reject an orientation reversal, a collapsed triangle, or a local turn
// greater than 60 degrees during any single edit.
fn compatible(before: [DVec3; 3], after: [DVec3; 3]) -> bool {
    let a = normal(before);
    let b = normal(after);
    a.dot(b) > 0.5 * a.length() * b.length()
}

impl Surface {
    pub fn split(
        &mut self,
        field: &impl Fn(Vec3) -> f32,
        options: RemeshOptions,
        reference: &Reference<'_>,
    ) -> Result<usize, GeometryError> {
        let topo = Topology::new(self)?;
        let mut mids = HashMap::new();
        let mut sizes = vec![0.; self.points.len()];
        for (i, &p) in self.points.iter().enumerate() {
            if !topo.star[i].is_empty() {
                sizes[i] = length(field, p)?;
            }
        }
        // Sample each triangle as well as the vertices and edge centers,
        // so a detail region can seed refinement inside a coarse face.
        let inner: Vec<_> = self
            .faces
            .iter()
            .map(|face| {
                let [a, b, c] = face.points(self);
                length(field, (a + b + c) / 3.)
            })
            .collect::<Result<_, _>>()?;
        let interior = topo
            .edges
            .into_iter()
            .map(|(key, [i, j])| (key, i, Some(j)));
        let rim = topo
            .boundary
            .into_iter()
            .filter(|_| options.split_boundary_edges)
            .map(|([a, b], i)| (edge(a, b), i, None));
        let mut count = self.faces.len();
        for (key @ [a, b], i, opposite) in interior.chain(rim) {
            let (p, q) = (self.points[a], self.points[b]);
            let center = (p + q) * 0.5;
            let target = length(field, center)?
                .min(sizes[a])
                .min(sizes[b])
                .min(inner[i])
                .min(opposite.map_or(f64::INFINITY, |j| inner[j]));
            if p.distance(q) <= LONG * target {
                continue;
            }
            // Each incident face contributes one extra child per split.
            count = count.saturating_add(1 + usize::from(opposite.is_some()));
            if count > options.max_triangles {
                return Err(Invalid("remesh triangle budget exceeded"));
            }
            check_grid(self.points.len() + 1, 1)?;
            let id = self.points.len();
            let (pos, attr) = if self.features.remove(&key) {
                self.features.extend([edge(a, id), edge(id, b)]);
                (center.as_vec3().as_dvec3(), None)
            } else {
                let (pos, sample) = reference.project(center, self.faces[i].patch)?;
                (pos, Some(sample))
            };
            self.points.push(pos);
            mids.insert(key, (id, attr));
        }
        if mids.is_empty() {
            return Ok(0);
        }
        let mut next = Vec::with_capacity(count);
        for &face in &self.faces {
            let [a, b, c] = face.corners;
            let marks = [(a, b), (b, c), (c, a)].map(|(u, v)| {
                mids.get(&edge(u.id, v.id)).map(|&(id, attr)| {
                    // A feature midpoint shares a geometric position. Each
                    // adjacent UV chart interpolates its own attributes.
                    let attr = attr.unwrap_or_else(|| {
                        Attributes::blend([u.attr, v.attr, v.attr], DVec3::new(0.5, 0.5, 0.))
                    });
                    Corner { id, attr }
                })
            });
            let start = next.len();
            split_triangle(face.corners, marks, |corners| {
                next.push(Face { corners, ..face })
            });
            let original = face.points(self);
            if next[start..]
                .iter()
                .any(|child| !compatible(original, child.points(self)))
            {
                return Err(Invalid("projected split would invert or collapse a face"));
            }
        }
        self.faces = next;
        Ok(mids.len())
    }

    pub fn collapse(
        &mut self,
        field: &impl Fn(Vec3) -> f32,
        reference: &Reference<'_>,
    ) -> Result<usize, GeometryError> {
        let topo = Topology::new(self)?;
        let mut short = Vec::new();
        for &([a, b], [i, _]) in &topo.edges {
            if topo.pinned[a] || topo.pinned[b] {
                continue;
            }
            let (p, q) = (self.points[a], self.points[b]);
            let target = length(field, (p + q) * 0.5)?
                .min(length(field, p)?)
                .min(length(field, q)?);
            let ratio = p.distance(q) / target;
            if ratio < SHORT {
                short.push((ratio, a, b, i));
            }
        }
        short.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut blocked = vec![false; self.points.len()];
        let mut count = 0;
        for (_, a, b, i) in short {
            if blocked[a] || blocked[b] {
                continue;
            }
            let (u, v) = (&topo.neighbors[a], &topo.neighbors[b]);
            // The two one-rings must intersect only in the two opposite
            // vertices. Contracting the last edge of a tetrahedron would
            // leave duplicate triangles even with two common neighbors.
            if (u.len() == 3 && v.len() == 3) || u.iter().filter(|x| v.contains(x)).count() != 2 {
                continue;
            }
            let candidate = (self.points[a] + self.points[b]) * 0.5;
            let (pos, attr) = reference.project(candidate, self.faces[i].patch)?;
            let mut valid = true;
            for &other in u.iter().chain(v) {
                if other == a || other == b {
                    continue;
                }
                let q = self.points[other];
                if pos.distance(q) > LONG * length(field, (pos + q) * 0.5)? {
                    valid = false;
                    break;
                }
            }
            if !valid {
                continue;
            }
            let star = topo.star[a].iter().chain(&topo.star[b]);
            for &f in star.clone() {
                let face = self.faces[f];
                let ids = face.ids();
                if ids.contains(&a) && ids.contains(&b) {
                    continue;
                }
                let old = face.points(self);
                let new = ids.map(|j| {
                    if j == a || j == b {
                        pos
                    } else {
                        self.points[j]
                    }
                });
                if !compatible(old, new) || quality(new) < quality(old) * 0.35 {
                    valid = false;
                    break;
                }
            }
            if !valid {
                continue;
            }
            self.points[a] = pos;
            for &f in star {
                for corner in &mut self.faces[f].corners {
                    if corner.id == a || corner.id == b {
                        *corner = Corner { id: a, attr };
                    }
                }
            }
            // Further edits in this sweep must use disjoint face stars.
            for &j in u.iter().chain(v) {
                blocked[j] = true;
            }
            count += 1;
        }
        self.faces.retain(|face| {
            let [a, b, c] = face.ids();
            a != b && b != c && c != a
        });
        Ok(count)
    }

    pub fn flip(&mut self) -> Result<usize, GeometryError> {
        let topo = Topology::new(self)?;
        let mut changed = vec![false; self.faces.len()];
        let mut added = HashSet::new();
        for (key @ [a, b], [i, j]) in topo.edges {
            if changed[i] || changed[j] || self.features.contains(&key) {
                continue;
            }
            let (left, right) = (self.faces[i], self.faces[j]);
            let [u, v, c] = left.from(a);
            let [_, _, d] = right.from(b);
            let diagonal = edge(c.id, d.id);
            if topo.neighbors[c.id].contains(&d.id) || added.contains(&diagonal) {
                continue;
            }
            let new_left = Face {
                corners: [c, d, v],
                ..left
            };
            let new_right = Face {
                corners: [d, c, u],
                ..right
            };
            let before = [left.points(self), right.points(self)];
            let after = [new_left.points(self), new_right.points(self)];
            let worst = |pair: [[DVec3; 3]; 2]| quality(pair[0]).min(quality(pair[1]));
            if worst(after) <= worst(before) + 1e-6
                || !before
                    .iter()
                    .all(|&x| after.iter().all(|&y| compatible(x, y)))
            {
                continue;
            }
            self.faces[i] = new_left;
            self.faces[j] = new_right;
            changed[i] = true;
            changed[j] = true;
            added.insert(diagonal);
        }
        Ok(added.len())
    }

    pub fn relax(&mut self, reference: &Reference<'_>) -> Result<usize, GeometryError> {
        let topo = Topology::new(self)?;
        let mut count = 0;
        for (i, ring) in topo.neighbors.iter().enumerate() {
            if topo.pinned[i] || ring.is_empty() {
                continue;
            }
            let star = &topo.star[i];
            let n = star
                .iter()
                .map(|&j| normal(self.faces[j].points(self)))
                .sum::<DVec3>();
            let Some(n) = n.try_normalize() else {
                continue;
            };
            let p = self.points[i];
            let delta = ring.iter().map(|&v| self.points[v] - p).sum::<DVec3>() / ring.len() as f64;
            let tangent = delta - n * n.dot(delta);
            let (pos, attr) = reference.project(p + 0.5 * tangent, self.faces[star[0]].patch)?;
            if pos == p {
                continue;
            }
            let mut before = 1f64;
            let mut after = 1f64;
            let mut valid = true;
            for &f in star {
                let face = self.faces[f];
                let old = face.points(self);
                let new = face
                    .ids()
                    .map(|v| if v == i { pos } else { self.points[v] });
                if !compatible(old, new) {
                    valid = false;
                    break;
                }
                before = before.min(quality(old));
                after = after.min(quality(new));
            }
            if !valid || after < 0.98 * before {
                continue;
            }
            self.points[i] = pos;
            for &f in star {
                for c in &mut self.faces[f].corners {
                    if c.id == i {
                        c.attr = attr;
                    }
                }
            }
            count += 1;
        }
        Ok(count)
    }
}

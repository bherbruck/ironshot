//! Geometry checks in world space. Closed meshes use even-odd interiors.
//! Distances between separated surfaces come from triangle pairs. Overlap
//! depth is sampled, so this is not a minimum translation distance.
use crate::Instance;
use glam::{DVec3 as V, Vec3};
use std::collections::HashMap;
type Triangle = [V; 3];
type Edge = [V; 2];
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("expected a finite affine transform and nondegenerate surface")]
    Surface,
    #[error("expected three equally sized finite poses and a positive time step")]
    Poses,
}
#[derive(Clone, Copy)]
struct Bounds {
    lo: V,
    hi: V,
}
impl Bounds {
    fn gap(self, other: Self) -> f64 {
        (self.lo - other.hi)
            .max(other.lo - self.hi)
            .max(V::ZERO)
            .length_squared()
    }
    fn distance(self, p: V) -> f64 {
        p.distance_squared(p.clamp(self.lo, self.hi))
    }
}
struct Node {
    bounds: Bounds,
    range: std::ops::Range<usize>,
    children: Option<Box<[Node; 2]>>,
}
impl Node {
    fn build(tris: &mut [Triangle], start: usize) -> Self {
        let inf = V::splat(f64::INFINITY);
        let bounds = tris
            .iter()
            .flatten()
            .fold(Bounds { lo: inf, hi: -inf }, |b, &p| Bounds {
                lo: b.lo.min(p),
                hi: b.hi.max(p),
            });
        let range = start..start + tris.len();
        let children = (tris.len() > 6).then(|| {
            let axis = (bounds.hi - bounds.lo).max_position();
            let mid = tris.len() / 2;
            let center = |t: &Triangle| t[0][axis] + t[1][axis] + t[2][axis];
            tris.select_nth_unstable_by(mid, |l, r| center(l).total_cmp(&center(r)));
            let (left, right) = tris.split_at_mut(mid);
            Box::new([Self::build(left, start), Self::build(right, start + mid)])
        });
        Self {
            bounds,
            range,
            children,
        }
    }
    fn query(
        &self,
        triangles: &[Triangle],
        p: V,
        closest: &mut f64,
        inside: &mut bool,
        closed: bool,
    ) {
        let b = self.bounds;
        let ray = closed
            && p.x < b.hi.x
            && p.y >= b.lo.y
            && p.y <= b.hi.y
            && p.z >= b.lo.z
            && p.z <= b.hi.z;
        if !ray && b.distance(p) >= *closest {
            return;
        }
        if let Some(nodes) = &self.children {
            let first = usize::from(nodes[0].bounds.distance(p) > nodes[1].bounds.distance(p));
            for i in [first, 1 - first] {
                nodes[i].query(triangles, p, closest, inside, ray);
            }
        } else {
            for &t in &triangles[self.range.clone()] {
                *closest = closest.min(point_distance(p, t));
                if ray && crosses(p, t) {
                    *inside = !*inside;
                }
            }
        }
    }
}
fn edges([a, b, c]: Triangle) -> [Edge; 3] {
    [[a, b], [b, c], [c, a]]
}
fn normal([a, b, c]: Triangle) -> V {
    (b - a).cross(c - a)
}
// Half-open edge coverage in YZ. Only one face owns a shared diagonal.
fn crosses(p: V, mut tri: Triangle) -> bool {
    let mut n = normal(tri);
    if n.x == 0. {
        return false;
    }
    if n.x < 0. {
        tri.swap(1, 2);
        n = -n;
    }
    if n.dot(tri[0] - p) <= 0. {
        return false;
    }
    edges(tri).into_iter().all(|[a, b]| {
        let edge = (a - p).cross(b - p).x;
        edge > 0. || (edge == 0. && (a.z < b.z || (a.z == b.z && a.y > b.y)))
    })
}
fn in_face(p: V, t: Triangle, n: V) -> bool {
    edges(t)
        .into_iter()
        .all(|[a, b]| (b - a).cross(p - a).dot(n) >= 0.)
}
fn segment(p: V, [a, b]: Edge) -> f64 {
    let d = b - a;
    p.distance_squared(a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.))
}
fn point_distance(p: V, t: Triangle) -> f64 {
    let n = normal(t);
    if in_face(p, t, n) {
        (p - t[0]).dot(n).powi(2) / n.length_squared()
    } else {
        edges(t)
            .into_iter()
            .map(|e| segment(p, e))
            .fold(f64::INFINITY, f64::min)
    }
}
// Interior edge pairs cover closest points missed by vertex tests.
fn edge_distance([a, b]: Edge, [c, d]: Edge) -> f64 {
    let (u, v) = (b - a, d - c);
    let n = u.cross(v);
    let det = n.length_squared();
    if det > 0. {
        let s = (c - a).cross(v).dot(n);
        let t = (c - a).cross(u).dot(n);
        if (0.0..=det).contains(&s) && (0.0..=det).contains(&t) {
            return (c - a).dot(n).powi(2) / det;
        }
    }
    f64::INFINITY
}
fn intersection([a, b]: Edge, t: Triangle) -> Option<V> {
    let n = normal(t);
    let s = n.dot(t[0] - a) / n.dot(b - a);
    if !(0.0..=1.).contains(&s) {
        return None;
    }
    let p = a + (b - a) * s;
    in_face(p, t, n).then_some(p)
}
/// Rebuild this hierarchy when the instance changes pose.
pub struct Surface {
    triangles: Vec<Triangle>,
    root: Node,
    closed: bool,
}
fn key(v: V) -> [u64; 3] {
    v.to_array().map(|x| if x == 0. { 0 } else { x.to_bits() })
}
impl Surface {
    pub fn new(instance: &Instance) -> Result<Self, Error> {
        let m = instance.transform.as_dmat4();
        if !m.is_finite() || m.row(3) != glam::DVec4::W {
            return Err(Error::Surface);
        }
        let positions: Vec<_> = instance
            .mesh
            .positions()
            .iter()
            .map(|v| m.transform_point3(v.as_dvec3()))
            .collect();
        let mut counts = HashMap::new();
        let mut triangles = Vec::new();
        for indices in instance.mesh.indices() {
            let t = indices.map(|id| positions[id as usize]);
            if normal(t).length_squared() == 0. {
                continue;
            }
            triangles.push(t);
            for [a, b] in edges(t) {
                let mut ends = [key(a), key(b)];
                ends.sort_unstable();
                *counts.entry(ends).or_insert(0usize) += 1;
            }
        }
        if triangles.is_empty() {
            return Err(Error::Surface);
        }
        let closed = counts.values().all(|&count| count == 2);
        let root = Node::build(&mut triangles, 0);
        Ok(Self {
            triangles,
            root,
            closed,
        })
    }
    pub fn is_closed(&self) -> bool {
        self.closed
    }
    /// Signed distance for closed shells, unsigned for open meshes.
    pub fn distance(&self, point: Vec3) -> Result<f64, Error> {
        if !point.is_finite() {
            return Err(Error::Surface);
        }
        Ok(self.signed(point.as_dvec3()))
    }
    fn signed(&self, p: V) -> f64 {
        let mut dist = f64::INFINITY;
        let mut inside = false;
        self.root
            .query(&self.triangles, p, &mut dist, &mut inside, self.closed);
        if inside { -dist.sqrt() } else { dist.sqrt() }
    }
    pub fn clearance(&self, other: &Self) -> Clearance {
        let mut check = Check {
            gap: f64::INFINITY,
            sum: V::ZERO,
            hits: 0,
        };
        check.pairs(self, &self.root, other, &other.root);
        let mut min = check.gap.sqrt();
        let mut penetrating_vertices = 0;
        if self.root.bounds.gap(other.root.bounds) == 0. {
            for (source, target) in [(self, other), (other, self)] {
                if !target.closed {
                    continue;
                }
                let mut seen = std::collections::HashSet::new();
                for &t in &source.triangles {
                    for p in t {
                        if target.root.bounds.distance(p) > 0. || !seen.insert(key(p)) {
                            continue;
                        }
                        let d = target.signed(p);
                        min = min.min(d);
                        penetrating_vertices += usize::from(d < -1e-8);
                    }
                    let center = (t[0] + t[1] + t[2]) / 3.;
                    if target.root.bounds.distance(center) == 0. {
                        min = min.min(target.signed(center));
                    }
                }
            }
            if self.closed && other.closed {
                let a = self.root.bounds;
                let b = other.root.bounds;
                let mid = (a.lo.max(b.lo) + a.hi.min(b.hi)) * 0.5;
                let interior = |p| self.signed(p).max(other.signed(p));
                min = min.min(interior(mid));
                if check.hits > 0 {
                    min = min.min(interior(check.sum / check.hits as f64));
                }
            }
        }
        Clearance {
            minimum: if min.abs() <= 1e-8 { 0. } else { min },
            penetrating_vertices,
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Clearance {
    /// Positive gap, zero for contact, negative for sampled penetration.
    pub minimum: f64,
    pub penetrating_vertices: usize,
}
struct Check {
    gap: f64,
    sum: V,
    hits: usize,
}
impl Check {
    fn pairs(&mut self, a: &Surface, na: &Node, b: &Surface, nb: &Node) {
        if na.bounds.gap(nb.bounds) > self.gap {
            return;
        }
        if let Some(nodes) = &na.children
            && (nb.children.is_none() || na.range.len() >= nb.range.len())
        {
            let first =
                usize::from(nodes[0].bounds.gap(nb.bounds) > nodes[1].bounds.gap(nb.bounds));
            for i in [first, 1 - first] {
                self.pairs(a, &nodes[i], b, nb);
            }
        } else if nb.children.is_some() {
            self.pairs(b, nb, a, na);
        } else {
            for &x in &a.triangles[na.range.clone()] {
                for &y in &b.triangles[nb.range.clone()] {
                    for (t, u) in [(x, y), (y, x)] {
                        for e in edges(t) {
                            if let Some(p) = intersection(e, u) {
                                self.sum += p;
                                self.hits += 1;
                                self.gap = 0.;
                            } else if self.gap > 0. {
                                self.gap = self.gap.min(point_distance(e[0], u));
                            }
                        }
                    }
                    if self.gap > 0. {
                        for e in edges(x) {
                            for f in edges(y) {
                                self.gap = self.gap.min(edge_distance(e, f));
                            }
                        }
                    }
                }
            }
        }
    }
}
#[derive(Debug, Default)]
pub struct Motion {
    pub speed: f64,
    pub acceleration: f64,
    pub fastest: usize,
    pub most_accelerated: usize,
}
/// Compare corresponding world-space vertices in three equally spaced poses.
pub fn motion([a, b, c]: [&[Vec3]; 3], step: std::time::Duration) -> Result<Motion, Error> {
    if a.is_empty() || a.len() != b.len() || a.len() != c.len() || step.is_zero() {
        return Err(Error::Poses);
    }
    let dt = step.as_secs_f64();
    let mut out = Motion::default();
    for i in 0..a.len() {
        let [x, y, z] = [a[i], b[i], c[i]].map(|v| v.as_dvec3());
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return Err(Error::Poses);
        }
        let speed = y.distance(x).max(z.distance(y)) / dt;
        let accel = ((z - y) - (y - x)).length() / (dt * dt);
        if speed > out.speed {
            out.speed = speed;
            out.fastest = i;
        }
        if accel > out.acceleration {
            out.acceleration = accel;
            out.most_accelerated = i;
        }
    }
    Ok(out)
}

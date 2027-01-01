//! Convex mesh contact generation. Each solid stores its actual supporting
//! polygons, excluding internal fan diagonals from the edge-axis tests.
use super::{
    Body, RigidError, Shape, World,
    collision::{Bounds, Contact},
};
use crate::Mesh;
use glam::{DMat3, DVec3, Mat3, Vec2, Vec3};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// Handle returned by [`World::convex_shape`]. Valid only in the world
/// that registered the mesh or a clone carrying the same registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HullId(pub(super) usize);

#[derive(Debug)]
struct Face {
    normal: Vec3,
    ring: Vec<usize>,
}

#[derive(Debug)]
pub(super) struct Hull {
    pub(super) points: Vec<Vec3>,
    pub(super) triangles: Vec<[usize; 3]>,
    faces: Vec<Face>,
    edges: Vec<[usize; 2]>,
    pub inertia: Mat3,
    pub inverse: Mat3,
    extent: f32,
    pub(super) inner: f32,
    pub(super) outer: f32,
}

impl World {
    /// Register a closed, outward-wound convex mesh centered at its mass
    /// centroid. Reuse the returned shape for multiple bodies in this world.
    /// The full uniform-density inertia tensor is integrated once in f64.
    pub fn convex_shape(&mut self, mesh: &Mesh) -> Result<Shape, RigidError> {
        self.register_hull(mesh, None)
    }

    pub(crate) fn register_hull(
        &mut self,
        mesh: &Mesh,
        face_normals: Option<&[Vec3]>,
    ) -> Result<Shape, RigidError> {
        let hull = Hull::new(mesh, face_normals)?;
        let id = HullId(self.hulls.len());
        self.hulls.push(Arc::new(hull));
        Ok(Shape::Convex(id))
    }
}

fn outer(p: DVec3) -> DMat3 {
    DMat3::from_cols(p * p.x, p * p.y, p * p.z)
}

impl Hull {
    fn new(mesh: &Mesh, face_normals: Option<&[Vec3]>) -> Result<Self, RigidError> {
        if face_normals.is_some_and(|n| n.len() != mesh.indices().len()) {
            return Err(RigidError::Hull);
        }
        let (lo, hi) = mesh.bounds();
        let extent = (hi - lo).max_element();
        if !extent.is_finite() || extent <= 0. {
            return Err(RigidError::Hull);
        }
        let mut points = Vec::new();
        let mut triangles = Vec::with_capacity(mesh.indices().len());
        let mut vertices = HashMap::new();
        let mut directed = HashSet::new();
        let mut planes: Vec<(Vec3, f32)> = Vec::new();
        let mut volume = 0.;
        let mut first = DVec3::ZERO;
        let mut second = DMat3::ZERO;
        for (index, tri) in mesh.indices().iter().enumerate() {
            let [i, j, k] = tri.map(|t| {
                let p = mesh.positions()[t as usize];
                let key = p.to_array().map(|x| if x == 0. { 0 } else { x.to_bits() });
                *vertices.entry(key).or_insert_with(|| {
                    points.push(p);
                    points.len() - 1
                })
            });
            for pair in [(i, j), (j, k), (k, i)] {
                if !directed.insert(pair) {
                    return Err(RigidError::Hull);
                }
            }
            let [a, b, c] = [i, j, k].map(|t| points[t].as_dvec3());
            triangles.push([i, j, k]);
            let six = a.dot(b.cross(c));
            if six <= 0. {
                return Err(RigidError::Hull);
            }
            // Barycentric integrals of x and xx^T on tetrahedron [0,a,b,c].
            let sum = a + b + c;
            volume += six;
            first += sum * (six / 4.);
            second += (outer(a) + outer(b) + outer(c) + outer(sum)) * (six / 20.);
            // Clipping in f64 preserves a more accurate plane for narrow
            // triangles than taking a cross product after conversion to f32.
            let n = face_normals
                .map_or_else(|| (b - a).cross(c - a).normalize().as_vec3(), |f| f[index]);
            let offset = n.dot(points[i]);
            if !planes.iter().any(|&(normal, h)| {
                normal.distance_squared(n) < 1e-9 && (h - offset).abs() < extent * 1e-5
            }) {
                planes.push((n, offset));
            }
        }
        if directed.iter().any(|&(i, j)| !directed.contains(&(j, i)))
            || points.len() + mesh.indices().len() != 2 + directed.len() / 2
            || first.length() > volume * f64::from(extent) * 1e-5
        {
            return Err(RigidError::Hull);
        }
        let cov = second * (1. / volume);
        let trace = cov.x_axis.x + cov.y_axis.y + cov.z_axis.z;
        let tensor = DMat3::IDENTITY * trace - cov;
        let inertia = tensor.as_mat3();
        let inverse = tensor.inverse().as_mat3();
        if !inverse.is_finite() || !inertia.is_finite() {
            return Err(RigidError::Hull);
        }
        let mut faces = Vec::new();
        let mut edges = Vec::new();
        let mut seen = HashSet::new();
        for (normal, h) in planes {
            let mut coplanar = Vec::new();
            for (i, &p) in points.iter().enumerate() {
                let d = p.dot(normal) - h;
                if d > extent * 2e-5 {
                    return Err(RigidError::Hull);
                }
                if d.abs() < extent * 1e-6 {
                    coplanar.push(i);
                }
            }
            let ring = outline(&points, normal, coplanar);
            if ring.len() < 3 {
                return Err(RigidError::Hull);
            }
            let mut prev = ring[ring.len() - 1];
            for &i in &ring {
                if seen.insert([prev.min(i), prev.max(i)]) {
                    edges.push([prev, i]);
                }
                prev = i;
            }
            faces.push(Face { normal, ring });
        }
        Ok(Self {
            inner: faces
                .iter()
                .map(|f| f.normal.dot(points[f.ring[0]]))
                .fold(f32::INFINITY, f32::min),
            outer: points.iter().map(|p| p.length()).fold(0., f32::max),
            points,
            triangles,
            faces,
            edges,
            inertia,
            inverse,
            extent,
        })
    }
}

// Monotone chain on the support plane gives a CCW perimeter without
// the center vertices used to triangulate a fracture cap.
fn outline(points: &[Vec3], normal: Vec3, indices: Vec<usize>) -> Vec<usize> {
    let u = normal.any_orthonormal_vector();
    let v = normal.cross(u);
    let mut projected: Vec<_> = indices
        .iter()
        .map(|&i| (Vec2::new(points[i].dot(u), points[i].dot(v)), i))
        .collect();
    projected.sort_by(|a, b| a.0.x.total_cmp(&b.0.x).then(a.0.y.total_cmp(&b.0.y)));
    let mut polygon: Vec<(Vec2, usize)> = Vec::new();
    for _ in 0..2 {
        let start = polygon.len();
        for &(p, index) in &projected {
            while polygon.len() >= start + 2 {
                let b = polygon[polygon.len() - 1].0;
                let a = polygon[polygon.len() - 2].0;
                if (b - a).perp_dot(p - b) > 0. {
                    break;
                }
                polygon.pop();
            }
            polygon.push((p, index));
        }
        polygon.pop();
        projected.reverse();
    }
    polygon.into_iter().map(|(_, i)| i).collect()
}

/// Cached transformed geometry shared by all narrow-phase pairs this tick.
pub(super) struct Posed {
    hull: Arc<Hull>,
    center: Vec3,
    points: Vec<Vec3>,
    normals: Vec<Vec3>,
}

impl Posed {
    pub fn new(world: &World, body: Body) -> Result<Option<Self>, RigidError> {
        let hull = match body.shape {
            Shape::Convex(id) => world.hulls[id.0].clone(),
            Shape::Box { half } if !world.hulls.is_empty() || world.ccd.is_some() => {
                let mesh = crate::geometry::cuboid(half * 2.).map_err(|_| RigidError::Hull)?;
                Arc::new(Hull::new(&mesh, None)?)
            }
            _ => return Ok(None),
        };
        Ok(Some(Self {
            hull,
            center: body.position,
            points: Vec::new(),
            normals: Vec::new(),
        }))
    }

    pub fn update(&mut self, body: Body, index: usize) -> Bounds {
        self.center = body.position;
        self.points.clear();
        self.normals.clear();
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        for &local in &self.hull.points {
            let p = body.position + body.rotation * local;
            min = min.min(p);
            max = max.max(p);
            self.points.push(p);
        }
        self.normals
            .extend(self.hull.faces.iter().map(|f| body.rotation * f.normal));
        Bounds { index, min, max }
    }

    pub fn floor(&self, a: usize, b: usize, y: f32, out: &mut Vec<Contact>) {
        for &p in &self.points {
            if p.y <= y {
                out.push(Contact {
                    a,
                    b,
                    normal: Vec3::Y,
                    point: p,
                    depth: y - p.y,
                });
            }
        }
    }

    pub(super) fn points(&self) -> &[Vec3] {
        &self.points
    }
    pub(super) fn normals(&self) -> &[Vec3] {
        &self.normals
    }
    pub(super) fn edges(&self) -> impl Iterator<Item = [Vec3; 2]> + '_ {
        self.hull
            .edges
            .iter()
            .map(|edge| edge.map(|i| self.points[i]))
    }
    pub(super) fn polygon(&self, index: usize) -> impl Iterator<Item = Vec3> + '_ {
        self.hull.faces[index].ring.iter().map(|&i| self.points[i])
    }

    fn support(&self, n: Vec3) -> Vec3 {
        self.points
            .iter()
            .copied()
            .max_by(|a, b| a.dot(n).total_cmp(&b.dot(n)))
            .unwrap()
    }

    pub(super) fn sphere(&self, p: Vec3, r: f32) -> Option<(Vec3, Vec3, f32)> {
        let mut maximum = f32::NEG_INFINITY;
        let mut axis = Vec3::ZERO;
        let mut closest = Vec3::ZERO;
        let mut best = f32::INFINITY;
        for (i, &n) in self.normals.iter().enumerate() {
            let a = self.polygon(i).next()?;
            let distance = (p - a).dot(n);
            if distance > r {
                return None;
            }
            if distance > maximum {
                maximum = distance;
                axis = n;
            }
            if distance <= 0. {
                continue;
            }
            let projection = p - n * distance;
            let mut inside = true;
            let mut prev = self.polygon(i).last()?;
            for v in self.polygon(i) {
                let e = v - prev;
                if e.cross(projection - prev).dot(n) < 0. {
                    inside = false;
                }
                let q = prev + e * ((p - prev).dot(e) / e.length_squared()).clamp(0., 1.);
                let d = q.distance_squared(p);
                if d < best {
                    best = d;
                    closest = q;
                }
                prev = v;
            }
            if inside && distance * distance < best {
                best = distance * distance;
                closest = projection;
            }
        }
        if maximum <= 0. {
            return Some((p - axis * ((r + maximum) * 0.5), axis, r - maximum));
        }
        let d = best.sqrt();
        if d > r {
            return None;
        }
        let n = (p - closest).try_normalize().unwrap_or(axis);
        Some((closest - n * ((r - d) * 0.5), n, r - d))
    }
}

enum Feature {
    FaceA(usize),
    FaceB(usize),
    Edge(Vec3),
}

fn closest_edges(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> Vec3 {
    let u = b - a;
    let v = d - c;
    let w = c - a;
    let uu = u.dot(u);
    let vv = v.dot(v);
    let uv = u.dot(v);
    let det = (uu * vv - uv * uv).max(uu * vv * f32::EPSILON);
    let s = ((w.dot(u) * vv - w.dot(v) * uv) / det).clamp(0., 1.);
    let t = ((uv * s - w.dot(v)) / vv).clamp(0., 1.);
    let s = ((w.dot(u) + uv * t) / uu).clamp(0., 1.);
    (a + s * u + c + t * v) * 0.5
}

fn clipped(
    reference: &Posed,
    face: usize,
    incident: &Posed,
    mut emit: impl FnMut(Vec3, f32),
) -> bool {
    let outward = reference.normals[face];
    let index = incident
        .normals
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.dot(outward).total_cmp(&b.dot(outward)))
        .unwrap()
        .0;
    let mut poly: Vec<_> = incident.polygon(index).collect();
    let mut next = Vec::with_capacity(poly.len() + 2);
    let mut a = reference.polygon(face).last().unwrap();
    for b in reference.polygon(face) {
        // Clip the incident polygon against the extruded reference face.
        let side = (b - a).cross(outward);
        next.clear();
        let mut prev = *poly.last().unwrap();
        let mut d0 = side.dot(prev - a);
        for &p in &poly {
            let d = side.dot(p - a);
            if (d0 < 0. && d > 0.) || (d0 > 0. && d < 0.) {
                next.push(prev.lerp(p, d0 / (d0 - d)));
            }
            if d <= 0. {
                next.push(p);
            }
            prev = p;
            d0 = d;
        }
        if next.is_empty() {
            return false;
        }
        std::mem::swap(&mut poly, &mut next);
        a = b;
    }
    let mut emitted = false;
    for p in poly {
        let depth = (a - p).dot(outward);
        if depth >= 0. {
            emit(p + outward * (depth * 0.5), depth);
            emitted = true;
        }
    }
    emitted
}

/// Separating axis theorem for convex polyhedra. Every potential
/// separating plane contacts a face, or an edge on each solid.
fn poly_pair(a: &Posed, b: &Posed, mut emit: impl FnMut(Vec3, Vec3, f32)) {
    let mut best = f32::INFINITY;
    let mut normal = Vec3::ZERO;
    let mut feature = Feature::FaceA(0);
    for (first, second, flip) in [(a, b, false), (b, a, true)] {
        for (i, &n) in first.normals.iter().enumerate() {
            let p = first.polygon(i).next().unwrap();
            let depth = (p - second.support(-n)).dot(n);
            if depth < 0. {
                return;
            }
            if depth < best {
                normal = if flip { n } else { -n };
                best = depth;
                feature = if flip {
                    Feature::FaceB(i)
                } else {
                    Feature::FaceA(i)
                };
            }
        }
    }

    let eps = (a.hull.extent + b.hull.extent) * 1e-6;
    for &[i, j] in &a.hull.edges {
        let (p, q) = (a.points[i], a.points[j]);
        let u = q - p;
        for &[k, l] in &b.hull.edges {
            let (r, s) = (b.points[k], b.points[l]);
            let v = s - r;
            let axis = u.cross(v);
            if axis.length_squared() <= 1e-12 * u.length_squared() * v.length_squared() {
                continue;
            }
            let mut n = axis.normalize();
            // A valid pair bounds opposite support planes. Reject pairs
            // facing away, or crossed by any other vertex of either hull.
            if (p - a.center).dot(n) > 0. {
                n = -n;
            }
            if (r - b.center).dot(n) < 0. {
                continue;
            }
            let depth = (r - p).dot(n);
            if depth >= best {
                continue;
            }
            if a.points.iter().any(|&x| (x - p).dot(n) < -eps)
                || b.points.iter().any(|&x| (x - r).dot(n) > eps)
            {
                continue;
            }
            if depth < -eps {
                return;
            }
            if depth + eps < best {
                best = depth.max(0.);
                normal = n;
                feature = Feature::Edge(closest_edges(p, q, r, s));
            }
        }
    }
    let mut manifold = |point, depth| emit(point, normal, depth);
    let found = match feature {
        Feature::FaceA(i) => clipped(a, i, b, &mut manifold),
        Feature::FaceB(i) => clipped(b, i, a, &mut manifold),
        Feature::Edge(p) => {
            manifold(p, best);
            true
        }
    };
    if !found {
        // At grazing configurations the support points can coincide even
        // when rounding empties the clipped polygon.
        emit((a.support(-normal) + b.support(normal)) * 0.5, normal, best);
    }
}

pub(super) fn pair(
    a: usize,
    b: usize,
    bodies: &[Body],
    poses: &[Option<Posed>],
    out: &mut Vec<Contact>,
) {
    let mut emit = |point, normal, depth| {
        out.push(Contact {
            a,
            b,
            point,
            normal,
            depth,
        })
    };
    match (bodies[a].shape, bodies[b].shape) {
        (Shape::Sphere { radius }, _) => {
            if let Some((p, n, d)) = poses[b]
                .as_ref()
                .unwrap()
                .sphere(bodies[a].position, radius)
            {
                emit(p, n, d);
            }
        }
        (_, Shape::Sphere { radius }) => {
            if let Some((p, n, d)) = poses[a]
                .as_ref()
                .unwrap()
                .sphere(bodies[b].position, radius)
            {
                emit(p, -n, d);
            }
        }
        _ => poly_pair(poses[a].as_ref().unwrap(), poses[b].as_ref().unwrap(), emit),
    }
}

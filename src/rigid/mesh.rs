//! Dynamic triangle solids. The render mesh can have concavities, multiple
//! shells, split normals and holes. Welding affects the collision mesh only.
use super::{
    Body, Instance, Mat3, RigidError, Shape, Vec3, World,
    collision::{Bounds, Contact},
    convex,
};
use crate::{Mesh, simulation::ccd};
use glam::{DMat3, DVec3};
use std::{collections::HashMap, sync::Arc};

mod boundary;
mod pairs;
mod sweep;
use boundary::Boundary;

/// Index into one world's registered triangle solids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshId(pub(super) usize);

/// Uniform-density mass properties, integrated over the signed volume.
#[derive(Debug, Clone, Copy)]
pub struct MeshProperties {
    pub volume: f64,
    /// Offset from the mesh origin to the rotation center.
    pub centroid: Vec3,
    /// About the centroid, in the registration axes, per kilogram.
    pub unit_inertia: Mat3,
}

#[derive(Debug)]
pub(super) struct Solid {
    boundary: Arc<Boundary>,
    properties: MeshProperties,
    pub inertia: Mat3,
    pub inverse: Mat3,
    pub outer: f32,
    pub inner: f32,
}

impl World {
    /// Register a closed solid, automatically centering its collision geometry
    /// on the volume centroid. Reuse this shape for any number of instances.
    /// Give each body the world-space position of its center of mass.
    pub fn mesh_shape(&mut self, mesh: &Mesh) -> Result<Shape, RigidError> {
        let solid = Solid::new(mesh, Mat3::IDENTITY)?;
        let id = MeshId(self.solids.len());
        self.solids.push(Arc::new(solid));
        Ok(Shape::Mesh(id))
    }

    /// Return the properties of a registered [Shape::Mesh].
    pub fn mesh_properties(&self, shape: Shape) -> Option<MeshProperties> {
        let Shape::Mesh(id) = shape else { return None };
        self.solids.get(id.0).map(|s| s.properties)
    }

    /// Bake an instance's linear transform into a triangle solid. This
    /// supports nonuniform scaling, reflections and shear. The returned
    /// body's initial orientation is identity. Pass it to [World::attach].
    pub fn mesh_body(&mut self, instance: &Instance, mass: f32) -> Result<Body, RigidError> {
        if !super::affine(instance.transform) {
            return Err(RigidError::Transform);
        }
        let solid = Solid::new(&instance.mesh, Mat3::from_mat4(instance.transform))?;
        let body = Body {
            shape: Shape::Mesh(MeshId(self.solids.len())),
            mass,
            position: instance.transform.w_axis.truncate() + solid.properties.centroid,
            ..Default::default()
        };
        body.validate()?;
        if mass > 0.
            && (!(solid.inertia * mass).is_finite() || !(solid.inverse * mass.recip()).is_finite())
        {
            return Err(RigidError::Body);
        }
        self.solids.push(Arc::new(solid));
        Ok(body)
    }
}

fn outer(v: DVec3) -> DMat3 {
    DMat3::from_cols(v * v.x, v * v.y, v * v.z)
}

impl Solid {
    fn new(mesh: &Mesh, linear: Mat3) -> Result<Self, RigidError> {
        let (lo, hi) = mesh.bounds();
        let origin = linear.as_dmat3() * ((lo.as_dvec3() + hi.as_dvec3()) * 0.5);
        let reflected = linear.determinant() < 0.;
        let mut weld = HashMap::new();
        let mut points = Vec::new();
        let mut triangles = Vec::with_capacity(mesh.indices().len());
        let mut volume = 0.;
        let mut first = DVec3::ZERO;
        let mut second = DMat3::ZERO;
        let mut area = 0.;
        for ids in mesh.indices() {
            let mut tri = ids.map(|id| {
                let p = mesh.positions()[id as usize];
                let key = p.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() });
                *weld.entry(key).or_insert_with(|| {
                    points.push(linear.as_dmat3() * p.as_dvec3() - origin);
                    points.len() - 1
                })
            });
            if reflected {
                tri.swap(1, 2);
            }
            let [a, b, c] = tri.map(|i| points[i]);
            let twice_area = (b - a).cross(c - a).length();
            if twice_area == 0. {
                return Err(RigidError::Mesh);
            }
            area += 0.5 * twice_area;
            // Signed tetrahedra allow the integration origin to lie outside
            // a concave part. The origin near its bounds reduces cancellation.
            let v = a.dot(b.cross(c)) / 6.;
            let sum = a + b + c;
            volume += v;
            first += sum * (v / 4.);
            second += (outer(a) + outer(b) + outer(c) + outer(sum)) * (v / 20.);
            triangles.push(tri);
        }
        if volume <= 0. || !volume.is_finite() {
            return Err(RigidError::Mesh);
        }
        let center = first / volume;
        let covariance = second * (1. / volume) - outer(center);
        let trace = covariance.x_axis.x + covariance.y_axis.y + covariance.z_axis.z;
        let tensor = DMat3::IDENTITY * trace - covariance;
        let inertia = tensor.as_mat3();
        let inverse = tensor.inverse().as_mat3();
        let centroid = (center + origin).as_vec3();
        if !inertia.is_finite()
            || !inverse.is_finite()
            || !centroid.is_finite()
            || tensor.x_axis.x <= 0.
            || tensor.x_axis.x * tensor.y_axis.y <= tensor.x_axis.y * tensor.x_axis.y
            || tensor.determinant() <= 0.
        {
            return Err(RigidError::Mesh);
        }
        let mut outer = 0_f32;
        for p in &mut points {
            *p -= center;
            outer = outer.max(p.length() as f32);
        }
        // A characteristic thickness even when the centroid is in a void.
        let inner = (volume / area) as f32;
        if !inner.is_normal() || !outer.is_normal() {
            return Err(RigidError::Mesh);
        }
        let boundary = Arc::new(Boundary::new(points, triangles)?);
        Ok(Self {
            boundary,
            properties: MeshProperties {
                volume,
                centroid,
                unit_inertia: inertia,
            },
            inertia,
            inverse,
            inner,
            outer,
        })
    }
}

#[derive(Default)]
pub(super) struct Cache {
    pub touching: std::collections::HashSet<(usize, usize)>,
    pub poses: Vec<Option<convex::Posed>>,
    surfaces: Vec<Option<Arc<Boundary>>>,
    pub remaining: usize,
    cuts: Vec<f64>,
}

impl Cache {
    pub fn initialize(&mut self, world: &World) -> Result<(), RigidError> {
        if !self.poses.is_empty() {
            return Ok(());
        }
        let include_meshes = world.ccd.is_some()
            || world
                .bodies
                .iter()
                .any(|b| matches!(b.shape, Shape::Mesh(_)));
        let mut surfaces = Vec::new();
        let mut poses = Vec::new();
        let mut converted = HashMap::new();
        for &body in &world.bodies {
            poses.push(convex::Posed::new(world, body)?);
            if !include_meshes {
                continue;
            }
            surfaces.push(match body.shape {
                Shape::Mesh(id) => Some(world.solids[id.0].boundary.clone()),
                Shape::Sphere { .. } => None,
                Shape::Box { half } => {
                    let mesh = crate::geometry::cuboid(half * 2.).map_err(|_| RigidError::Mesh)?;
                    Some(Solid::new(&mesh, Mat3::IDENTITY)?.boundary)
                }
                Shape::Convex(id) => {
                    let hull = &world.hulls[id.0];
                    if let std::collections::hash_map::Entry::Vacant(slot) = converted.entry(id.0) {
                        slot.insert(Arc::new(Boundary::new(
                            hull.points.iter().map(|p| p.as_dvec3()).collect(),
                            hull.triangles.clone(),
                        )?));
                    }
                    Some(converted[&id.0].clone())
                }
            });
        }
        self.poses = poses;
        self.surfaces = surfaces;
        Ok(())
    }

    pub fn bounds(&mut self, world: &World, i: usize, body: Body) -> Bounds {
        if let Shape::Mesh(id) = body.shape {
            let solid = &world.solids[id.0];
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = Vec3::splat(f32::NEG_INFINITY);
            for &p in &solid.boundary.points {
                let v = body.position + body.rotation * p.as_vec3();
                min = min.min(v);
                max = max.max(v);
            }
            return Bounds { index: i, min, max };
        }
        match self.poses[i].as_mut() {
            Some(pose) => pose.update(body, i),
            None => Bounds::new(i, body),
        }
    }
}

/// Keep the floor sweep on the physical surface. Only body pairs use
/// the extra clearance and rounding tolerance in the broad phase.
pub(super) fn pair_bounds(world: &World, body: Body, mut bounds: Bounds) -> Bounds {
    if matches!(body.shape, Shape::Mesh(_)) {
        let pad = Vec3::splat(world.mesh_margin + margin(world, body));
        bounds.min -= pad;
        bounds.max += pad;
    }
    bounds
}

fn margin(world: &World, b: Body) -> f32 {
    let Shape::Mesh(id) = b.shape else { return 0. };
    8. * f32::EPSILON * (world.solids[id.0].outer + b.position.abs().max_element())
}

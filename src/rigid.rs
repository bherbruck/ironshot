//! Seekable rigid-body dynamics for assembly drops and staged releases.
//!
//! This port of Bloodshot's rigid solver uses metres, seconds, kilograms,
//! and Y up. Set [`World::ccd`] to `Some(CcdOptions::default())` when
//! parts may cross each other within a single tick.
//!
//! ```
//! use ironshot::{Instance, Material, Scene, geometry, glam::Vec3, rigid::{Body,World}};
//! use std::time::Duration;
//!
//! let mut scene = Scene::default();
//! let part = geometry::cuboid(Vec3::new(0.4, 0.2, 0.6))?;
//! let pose = ironshot::glam::Mat4::from_translation(Vec3::Y * 2.0);
//! scene.push(Instance::new(part, Material::default()).with_transform(pose));
//!
//! let mut world = World::default();
//! let instance = &scene.instances[0];
//! let mut body = Body::from_box(instance, 1.0)?;
//! body.release = Duration::from_millis(200);
//! let id = world.attach(instance, body)?;
//! world.impulse(id, body.release, Vec3::X * 0.15, Vec3::Z * 0.3)?;
//! let mut solver = world.solver()?;
//! solver.seek(Duration::from_millis(500))?;
//! solver.apply(&mut scene)?;
//! assert!(scene.instances[0].transform.w_axis.y < 2.0);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod ccd;
pub use ccd::CcdOptions;
mod collision;
mod convex;
pub use convex::HullId;
mod dynamics;
mod mesh;
mod rotation;
pub use mesh::{MeshId, MeshProperties};
#[cfg(test)]
mod tests;

use crate::{Instance, Scene};
use glam::{Mat3, Mat4, Quat, Vec3, Vec4};
use std::{collections::HashMap, time::Duration};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RigidError {
    #[error(
        "expected a registered, convex, outward-wound closed hull centered at its volume centroid"
    )]
    Hull,
    #[error(
        "expected a closed, consistently outward-wound triangle solid with finite positive volume and inertia"
    )]
    Mesh,
    #[error(
        "triangle collision work limit exceeded, reduce proxy detail or increase mesh_test_limit"
    )]
    MeshBudget,
    #[error("invalid collider, material, pose, velocity or mass")]
    Body,
    #[error("CCD substep budget exhausted, increase the tick rate or CCD budget")]
    CcdBudget,
    #[error("invalid gravity, floor, tick rate, iteration count or CCD settings")]
    Settings,
    #[error("the mesh bounds require a nonsingular, unsheared instance transform")]
    Transform,
    #[error("missing, duplicate or reserved scene instance ID {0}")]
    Binding(u32),
    #[error("unknown rigid body index {0}")]
    Index(usize),
    #[error("invalid impulse, unknown body or impulse scheduled before release")]
    Impulse,
    #[error("seek exceeds the simulation clock")]
    Time,
    #[error("nonfinite rigid-body state, reduce the impulse or increase the tick rate")]
    Diverged,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// A collision mesh registered in this world using [`World::convex_shape`].
    Convex(HullId),
    /// Closed triangle solid with its original concavities and through holes.
    Mesh(MeshId),
    Sphere {
        radius: f32,
    },
    /// Half lengths measured along local body axes.
    Box {
        half: Vec3,
    },
}

/// Pose and velocities are in world coordinates. Rotation maps local axes
/// to world axes. A mass of zero fixes the collider in place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub shape: Shape,
    pub mass: f32,
    pub position: Vec3,
    pub rotation: Quat,
    pub velocity: Vec3,
    /// Radians per second around the world-space spin axis.
    pub angular_velocity: Vec3,
    /// Coefficient of Coulomb friction. Pairs use the geometric mean.
    pub friction: f32,
    /// In `[0,1]`. Pairs use the larger value.
    pub restitution: f32,
    /// Hold this part fixed until the first tick at or after this time.
    pub release: Duration,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            shape: Shape::Box {
                half: Vec3::splat(0.5),
            },
            mass: 1.,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
            friction: 0.5,
            restitution: 0.,
            release: Duration::ZERO,
        }
    }
}

fn valid_surface(friction: f32, restitution: f32) -> bool {
    friction.is_finite() && friction >= 0. && (0.0..=1.).contains(&restitution)
}

fn affine(m: Mat4) -> bool {
    m.is_finite() && m.row(3) == Vec4::W && m.determinant() != 0. && m.inverse().is_finite()
}

impl Body {
    /// Fit the oriented box of a mesh, including its initial scale and any
    /// offset between the modeling origin and the center of its bounds.
    pub fn from_box(instance: &Instance, mass: f32) -> Result<Self, RigidError> {
        let m = instance.transform;
        if !affine(m) {
            return Err(RigidError::Transform);
        }
        let (scale, rotation, _) = m.to_scale_rotation_translation();
        let linear = Mat3::from_mat4(m);
        let basis = linear * Mat3::from_diagonal(scale.recip());
        if !rotation.is_normalized() || !basis.abs_diff_eq(Mat3::from_quat(rotation), 1e-5) {
            return Err(RigidError::Transform);
        }
        let (lo, hi) = instance.mesh.bounds();
        let body = Self {
            mass,
            rotation,
            position: m.transform_point3(0.5 * (lo + hi)),
            shape: Shape::Box {
                half: 0.5 * (hi - lo) * scale.abs(),
            },
            ..Self::default()
        };
        body.validate()?;
        Ok(body)
    }

    /// Center-of-mass transform without the render mesh's local offset.
    pub fn matrix(self) -> Mat4 {
        Mat4::from_rotation_translation(self.rotation, self.position)
    }

    fn finite(self) -> bool {
        self.position.is_finite()
            && self.velocity.is_finite()
            && self.angular_velocity.is_finite()
            && self.rotation.is_normalized()
    }

    fn validate(self) -> Result<(), RigidError> {
        let extents = match self.shape {
            Shape::Convex(_) | Shape::Mesh(_) => Vec3::ONE,
            Shape::Sphere { radius } => Vec3::splat(radius),
            Shape::Box { half } => half,
        };
        if !self.finite()
            || !self.mass.is_finite()
            || self.mass < 0.
            || !valid_surface(self.friction, self.restitution)
            || !extents.is_finite()
            || extents.min_element() <= 0.
            || (self.mass > 0.
                && !matches!(self.shape, Shape::Convex(_) | Shape::Mesh(_))
                && (!self.inertia().recip().is_finite()
                    || !self.inertia().is_finite()
                    || !self.mass.recip().is_finite()))
        {
            return Err(RigidError::Body);
        }
        Ok(())
    }

    fn inertia(self) -> Vec3 {
        match self.shape {
            Shape::Convex(_) | Shape::Mesh(_) => {
                unreachable!("solids use their full inertia tensor")
            }
            Shape::Sphere { radius } => Vec3::splat(0.4 * self.mass * radius * radius),
            Shape::Box { half } => {
                let h = half * half;
                Vec3::new(h.y + h.z, h.z + h.x, h.x + h.y) * (self.mass / 3.)
            }
        }
    }
}

/// The horizontal plane at `y = height`.
#[derive(Clone, Copy, Debug)]
pub struct Floor {
    pub height: f32,
    pub friction: f32,
    pub restitution: f32,
}

/// A solved contact from one discrete tick or CCD substep. The impulse
/// acts on body `a`. Body `b` receives the opposite impulse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    pub time: Duration,
    pub a: usize,
    /// The horizontal floor has no body index.
    pub b: Option<usize>,
    pub point: Vec3,
    /// Unit normal from the second surface towards the first.
    pub normal: Vec3,
    /// Pre-correction overlap in metres.
    pub depth: f32,
    /// Nonnegative normal impulse in N·s, excluding positional repair.
    pub normal_impulse: f32,
    pub friction_impulse: Vec3,
}

impl Impact {
    pub fn impulse(self) -> Vec3 {
        self.normal * self.normal_impulse + self.friction_impulse
    }
}

impl Default for Floor {
    fn default() -> Self {
        Self {
            height: 0.,
            friction: 0.6,
            restitution: 0.,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Binding {
    id: u32,
    body: usize,
    local: Mat4,
}

#[derive(Clone, Copy, Debug)]
struct Impulse {
    body: usize,
    time: Duration,
    offset: Vec3,
    impulse: Vec3,
}

#[derive(Debug, Clone)]
pub struct World {
    pub gravity: Vec3,
    pub ticks_per_second: u16,
    pub iterations: u8,
    pub floor: Option<Floor>,
    /// Opt into swept time-of-impact handling. Disabled by default.
    pub ccd: Option<CcdOptions>,
    /// Additional collision envelope for triangle solids, in metres.
    pub mesh_margin: f32,
    /// Limit triangle visits across contact detection and CCD per tick.
    pub mesh_test_limit: usize,
    bodies: Vec<Body>,
    bindings: Vec<Binding>,
    impulses: Vec<Impulse>,
    hulls: Vec<std::sync::Arc<convex::Hull>>,
    solids: Vec<std::sync::Arc<mesh::Solid>>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            gravity: Vec3::NEG_Y * 9.81,
            ticks_per_second: 240,
            iterations: 12,
            floor: Some(Floor::default()),
            ccd: None,
            mesh_margin: 0.,
            mesh_test_limit: 2_000_000,
            bodies: Vec::new(),
            bindings: Vec::new(),
            impulses: Vec::new(),
            hulls: Vec::new(),
            solids: Vec::new(),
        }
    }
}

const NANOS: u128 = 1_000_000_000;

impl World {
    pub fn add_body(&mut self, body: Body) -> Result<usize, RigidError> {
        body.validate()?;
        if let Shape::Mesh(id) = body.shape {
            let solid = self.solids.get(id.0).ok_or(RigidError::Mesh)?;
            if body.mass > 0.
                && (!(solid.inertia * body.mass).is_finite()
                    || !(solid.inverse * body.mass.recip()).is_finite())
            {
                return Err(RigidError::Body);
            }
        }
        if let Shape::Convex(id) = body.shape {
            let hull = self.hulls.get(id.0).ok_or(RigidError::Hull)?;
            if body.mass > 0.
                && (!(hull.inertia * body.mass).is_finite()
                    || !(hull.inverse * body.mass.recip()).is_finite())
            {
                return Err(RigidError::Body);
            }
        }
        let id = self.bodies.len();
        self.bodies.push(body);
        Ok(id)
    }

    /// Bind by stable scene ID. The instance's initial transform relative
    /// to the body is preserved, including nonuniform scale and reflection.
    pub fn attach(&mut self, instance: &Instance, body: Body) -> Result<usize, RigidError> {
        let index = self.add_body(body)?;
        if let Err(err) = self.bind(index, instance) {
            self.bodies.pop();
            return Err(err);
        }
        Ok(index)
    }

    /// Attach another visual part to an existing rigid body. Multiple
    /// instances can share a single collision proxy and move together.
    pub fn bind(&mut self, index: usize, instance: &Instance) -> Result<(), RigidError> {
        let body = self.bodies.get(index).ok_or(RigidError::Index(index))?;
        if instance.id == 0 || self.bindings.iter().any(|b| b.id == instance.id) {
            return Err(RigidError::Binding(instance.id));
        }
        // Invert the rigid pose explicitly, keeping the homogeneous row
        // exactly [0, 0, 0, 1] as required by scene validation.
        let inverse =
            Mat4::from_quat(body.rotation.conjugate()) * Mat4::from_translation(-body.position);
        let local = inverse * instance.transform;
        if !affine(local) {
            return Err(RigidError::Transform);
        }
        self.bindings.push(Binding {
            id: instance.id,
            body: index,
            local,
        });
        Ok(())
    }

    /// Apply a world-space impulse (N·s) at an offset in body coordinates.
    /// A noncentral kick produces both translation and rotation. Events at
    /// the same tick run in insertion order.
    pub fn impulse(
        &mut self,
        body: usize,
        time: Duration,
        offset: Vec3,
        impulse: Vec3,
    ) -> Result<(), RigidError> {
        let part = self.bodies.get(body).ok_or(RigidError::Impulse)?;
        if part.mass == 0. || time < part.release || !offset.is_finite() || !impulse.is_finite() {
            return Err(RigidError::Impulse);
        }
        self.impulses.push(Impulse {
            body,
            time,
            offset,
            impulse,
        });
        Ok(())
    }

    fn tick(&self, time: Duration) -> u128 {
        (time.as_nanos() * u128::from(self.ticks_per_second)).div_ceil(NANOS)
    }

    pub fn solver(&self) -> Result<Solver<'_>, RigidError> {
        if self.ticks_per_second == 0
            || !self.mesh_margin.is_finite()
            || self.mesh_margin < 0.
            || self.mesh_test_limit == 0
            || self.iterations == 0
            || !self.gravity.is_finite()
            || self.ccd.is_some_and(|c| !c.valid())
            || self
                .floor
                .is_some_and(|f| !f.height.is_finite() || !valid_surface(f.friction, f.restitution))
        {
            return Err(RigidError::Settings);
        }
        let mut state = self.bodies.clone();
        // A static slot lets the impulse solver handle the plane and
        // ordinary body pairs through the same constraint equations.
        if let Some(floor) = self.floor {
            state.push(Body {
                mass: 0.,
                friction: floor.friction,
                restitution: floor.restitution,
                position: Vec3::Y * floor.height,
                ..Default::default()
            });
        }
        let mut solver = Solver {
            world: self,
            tick: 0,
            initial: state.clone(),
            display: state.clone(),
            state,
            scratch: Default::default(),
            whole_impacts: Vec::new(),
        };
        solver.reset();
        solver.display.copy_from_slice(&solver.state);
        if solver.state.iter().any(|b| !b.finite()) {
            return Err(RigidError::Diverged);
        }
        Ok(solver)
    }
}

/// A playhead with private integration state. The world remains immutable.
pub struct Solver<'a> {
    world: &'a World,
    tick: u64,
    initial: Vec<Body>,
    state: Vec<Body>,
    display: Vec<Body>,
    scratch: dynamics::Scratch,
    whole_impacts: Vec<Impact>,
}

impl Solver<'_> {
    pub(crate) fn advance_slice(
        &mut self,
        interval: std::ops::Range<f64>,
    ) -> Result<(), RigidError> {
        self.scratch
            .slice(self.world, &mut self.state, self.tick, interval)
    }

    pub(crate) fn mobility(&self, index: usize) -> (f32, Mat3) {
        dynamics::mobility(self.world, self.state[index], self.tick)
    }

    // Only the coupled solver may change velocities between rigid slices.
    pub(crate) fn coupled_state(&mut self) -> &mut [Body] {
        &mut self.state[..self.world.bodies.len()]
    }

    pub(crate) fn finish_tick(&mut self) -> Result<(), RigidError> {
        self.tick += 1;
        dynamics::events(self.world, &mut self.state, self.tick);
        if self.state.iter().any(|body| !body.finite()) {
            return Err(RigidError::Diverged);
        }
        self.display.copy_from_slice(&self.state);
        Ok(())
    }

    fn reset(&mut self) {
        self.state.copy_from_slice(&self.initial);
        self.tick = 0;
        self.whole_impacts.clear();
        self.scratch.impacts.clear();
        dynamics::events(self.world, &mut self.state, 0);
    }

    pub fn bodies(&self) -> &[Body] {
        &self.display[..self.world.bodies.len()]
    }

    /// Contacts in the tick ending at the current whole-tick boundary.
    /// For a fractional seek with CCD, report the partial tick instead.
    /// With discrete interpolation no future impulses are exposed.
    pub fn impacts(&self) -> &[Impact] {
        &self.scratch.impacts
    }

    /// Seek in absolute time. Playback caches whole ticks, rewinding replays
    /// from the start. Interpolated poses never feed back into the integrator.
    pub fn seek(&mut self, time: Duration) -> Result<(), RigidError> {
        let ticks = time.as_nanos() * u128::from(self.world.ticks_per_second);
        let target = u64::try_from(ticks / NANOS).map_err(|_| RigidError::Time)?;
        if target < self.tick {
            self.reset();
        }
        while self.tick < target {
            if let Err(err) = self.scratch.step(self.world, &mut self.state, self.tick) {
                self.reset();
                return Err(err);
            }
            self.tick += 1;
            if self.tick == target {
                self.whole_impacts.clone_from(&self.scratch.impacts);
            }
        }
        self.display.copy_from_slice(&self.state);
        let fraction = (ticks % NANOS) as f32 / NANOS as f32;
        if fraction > 0.
            && let Some(ccd) = self.world.ccd
        {
            // Simulate the partial interval on a copy. Interpolating across
            // a bounce would erase its actual time and approach trajectory.
            if let Err(err) =
                self.scratch
                    .continuous(self.world, &mut self.display, self.tick, ccd, fraction)
            {
                self.display.copy_from_slice(&self.state);
                return Err(err);
            }
        } else if fraction > 0. {
            if let Err(err) = self.scratch.step(self.world, &mut self.display, self.tick) {
                self.display.copy_from_slice(&self.state);
                return Err(err);
            }
            for (b, a) in self.display.iter_mut().zip(&self.state) {
                b.position = a.position.lerp(b.position, fraction);
                b.rotation = a.rotation.slerp(b.rotation, fraction).normalize();
                // Impulse discontinuities occur at the next whole tick.
                b.velocity = a.velocity;
                b.angular_velocity = a.angular_velocity;
            }
        }
        if fraction == 0. || self.world.ccd.is_none() {
            self.scratch.impacts.clone_from(&self.whole_impacts);
        }
        Ok(())
    }

    /// Write bound transforms atomically. Meshes, materials, unbound
    /// instances and picking IDs remain unchanged.
    pub fn apply(&self, scene: &mut Scene) -> Result<(), RigidError> {
        let mut slots = HashMap::new();
        for (i, item) in scene.instances.iter().enumerate() {
            if slots.insert(item.id, i).is_some() {
                return Err(RigidError::Binding(item.id));
            }
        }
        let mut updates = Vec::with_capacity(self.world.bindings.len());
        for binding in &self.world.bindings {
            let index = *slots
                .get(&binding.id)
                .ok_or(RigidError::Binding(binding.id))?;
            let pose = self.display[binding.body].matrix() * binding.local;
            if !affine(pose) {
                return Err(RigidError::Diverged);
            }
            updates.push((index, pose));
        }
        for (index, pose) in updates {
            scene.instances[index].transform = pose;
        }
        Ok(())
    }
}

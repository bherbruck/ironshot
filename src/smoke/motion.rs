//! Prescribed rigid-body motion shared by the flow grid and scene geometry.

use super::{Grid, Plume, SmokeError, Solver, Source, Walls};
use crate::geometry::sdf::Sdf;
use glam::{Mat4, Quat, Vec3, Vec4};
use std::sync::Arc;

/// A rigid transform and its instantaneous derivatives, in world space.
/// Angular velocity is in radians per second about `position`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kinematics {
    pub position: Vec3,
    pub rotation: Quat,
    pub velocity: Vec3,
    pub angular_velocity: Vec3,
}

impl Default for Kinematics {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
        }
    }
}

impl Kinematics {
    /// Derive a world-space twist from a position and unit-quaternion
    /// track. Samples one millisecond on each side of the requested time,
    /// using a one-sided difference at zero and a shortest-arc rotation.
    /// Use explicit velocities for discontinuities or very fast motion.
    pub fn from_path(seconds: f64, path: impl Fn(f64) -> (Vec3, Quat)) -> Self {
        let start = (seconds - 0.001).max(0.);
        let end = seconds + 0.001;
        let dt = (end - start) as f32;
        let (position, rotation) = path(seconds);
        let (a, qa) = path(start);
        let (b, qb) = path(end);
        let mut turn = qb * qa.conjugate();
        if turn.w < 0. {
            turn = -turn;
        }
        let v = Vec3::new(turn.x, turn.y, turn.z);
        let scale = if v.length() > 1e-7 {
            2. * v.length().atan2(turn.w) / v.length()
        } else {
            2.
        };
        Self {
            position,
            rotation,
            velocity: (b - a) / dt,
            angular_velocity: v * (scale / dt),
        }
    }

    /// Advance under constant world linear and angular velocity.
    pub fn advance(self, seconds: f64) -> Self {
        let dt = seconds as f32;
        Self {
            position: self.position + dt * self.velocity,
            rotation: (Quat::from_scaled_axis(dt * self.angular_velocity) * self.rotation)
                .normalize(),
            ..self
        }
    }
    pub fn matrix(self) -> Mat4 {
        Mat4::from_rotation_translation(self.rotation, self.position)
    }
    pub fn velocity_at(self, point: Vec3) -> Vec3 {
        self.velocity + self.angular_velocity.cross(point - self.position)
    }
    fn valid(self) -> bool {
        self.position.is_finite()
            && self.rotation.is_normalized()
            && self.velocity.is_finite()
            && self.angular_velocity.is_finite()
    }
}

/// A rigid signed distance field with optional local-space smoke or fuel
/// outlets. Supply a deterministic function of absolute simulation seconds.
/// A closure can sample animation curves or a previously baked rigid shot.
#[derive(Clone)]
pub struct MovingBody {
    shape: Option<Sdf>,
    radius: f32,
    motion: Arc<dyn Fn(f64) -> Kinematics + Send + Sync>,
    /// The local velocity is rotated and added to the velocity of the body
    /// at each outlet sample. Place the aperture outside the solid.
    pub sources: Vec<Source>,
}

impl MovingBody {
    /// `radius` bounds the entire local solid about the rotation origin.
    /// The solver uses it for voxel culling and motion substeps.
    pub fn solid(
        shape: Sdf,
        radius: f32,
        motion: impl Fn(f64) -> Kinematics + Send + Sync + 'static,
    ) -> Self {
        Self {
            shape: Some(shape),
            radius,
            motion: Arc::new(motion),
            sources: Vec::new(),
        }
    }

    /// A moving emitter with no solid geometry.
    pub fn emitter(
        source: Source,
        motion: impl Fn(f64) -> Kinematics + Send + Sync + 'static,
    ) -> Self {
        Self {
            shape: None,
            radius: 0.,
            motion: Arc::new(motion),
            sources: vec![source],
        }
    }

    /// Use the same sampled pose to place visible geometry in the scene.
    pub fn pose(&self, seconds: f64) -> Kinematics {
        (self.motion)(seconds)
    }

    fn reach(&self) -> f32 {
        self.sources
            .iter()
            .map(|s| s.center.length() + s.radius)
            .fold(self.radius, f32::max)
    }
}

pub(super) struct Motion {
    fixed: Vec<bool>,
    previous: Vec<bool>,
    /// Zero for static cells. Other values are one-based indices into poses.
    pub(super) owner: Vec<u16>,
    pub poses: Vec<Kinematics>,
}

impl Plume {
    /// Attach moving solids and local sources without changing the original
    /// plume. Static solids take precedence, then moving bodies in slice order.
    /// Every callback must reproduce its pose and velocity on rewind.
    pub fn solver_with_motion<'a>(
        &'a self,
        bodies: &'a [MovingBody],
    ) -> Result<Solver<'a>, SmokeError> {
        let mut solver = self.solver()?;
        if bodies.is_empty() {
            return Ok(solver);
        }
        if bodies.len() > u16::MAX as usize
            || bodies.iter().any(|b| {
                !b.radius.is_finite()
                    || (b.shape.is_some() && b.radius <= 0.)
                    || b.sources.iter().any(|s| !s.valid())
                    || !b.reach().is_finite()
            })
        {
            return Err(SmokeError::Settings);
        }
        let walls = &mut solver.walls;
        walls.allocate_motion(bodies.len());
        solver.bodies = bodies;
        solver.reactive |= bodies.iter().flat_map(|b| &b.sources).any(|s| s.fuel > 0.);
        solver.reset()?;
        Ok(solver)
    }
}

impl Walls {
    pub(super) fn allocate_motion(&mut self, count: usize) {
        self.motion = Some(Motion {
            fixed: self.solid.clone(),
            previous: self.solid.clone(),
            owner: vec![0; self.solid.len()],
            poses: vec![Kinematics::default(); count],
        });
    }

    pub(super) fn wall_velocity(&self, i: usize, world: Vec3) -> Vec3 {
        let Some(m) = &self.motion else {
            return Vec3::ZERO;
        };
        let owner = m.owner[i];
        if owner == 0 {
            Vec3::ZERO
        } else {
            m.poses[usize::from(owner - 1)].velocity_at(world)
        }
    }

    /// Rebuild only the time-dependent occupancy. The pressure stencil, ray
    /// occlusion and both directions of the advection trace share this mask.
    pub(super) fn move_to(
        &mut self,
        grid: Grid,
        bodies: &[MovingBody],
        seconds: f64,
    ) -> Result<(), SmokeError> {
        self.place(
            grid,
            bodies
                .iter()
                .map(|body| (body.shape.as_ref(), body.radius, body.pose(seconds))),
        )
    }

    pub(super) fn place<'a>(
        &mut self,
        grid: Grid,
        bodies: impl Iterator<Item = (Option<&'a Sdf>, f32, Kinematics)>,
    ) -> Result<(), SmokeError> {
        let Some(motion) = &mut self.motion else {
            return Ok(());
        };
        std::mem::swap(&mut motion.previous, &mut self.solid);
        self.solid.copy_from_slice(&motion.fixed);
        motion.owner.fill(0);
        for (id, (shape, radius, pose)) in bodies.enumerate() {
            if !pose.valid() {
                return Err(SmokeError::Settings);
            }
            motion.poses[id] = pose;
            let Some(shape) = shape else { continue };
            let center = grid.local(pose.position);
            let span = radius / grid.cell;
            let low = (center - span).ceil().max(Vec3::ONE).as_uvec3();
            let high = (center + span).floor().min(grid.limit - 1.).as_uvec3();
            let inverse = pose.rotation.conjugate();
            for z in low.z..=high.z {
                for y in low.y..=high.y {
                    let row = z as usize * grid.strides[2] + y as usize * grid.strides[1];
                    for x in low.x..=high.x {
                        let i = row + x as usize;
                        if self.solid[i] {
                            continue;
                        }
                        let p = Vec3::new(x as f32, y as f32, z as f32);
                        let local = inverse * (grid.world(p) - pose.position);
                        let d = shape.distance(local);
                        if !d.is_finite() {
                            return Err(SmokeError::Settings);
                        }
                        if d <= 0. {
                            self.solid[i] = true;
                            motion.owner[i] = (id + 1) as u16;
                        }
                    }
                }
            }
        }
        self.active = self.solid.contains(&true);
        self.update_open(grid);
        Ok(())
    }
}

impl Solver<'_> {
    /// Simulation seconds at the latest complete tick. This includes any
    /// quantization applied by [Self::seek] to the requested timestamp.
    pub fn seconds(&self) -> f64 {
        self.tick as f64 / f64::from(self.config.ticks_per_second)
    }

    /// Evaluate the actual rigid velocity inside a voxelized obstacle.
    /// Static obstacles return zero. Air returns None.
    pub fn obstacle_velocity(&self, point: Vec3) -> Option<Vec3> {
        let i = self.walls.solid_index(self.grid, self.grid.local(point))?;
        Some(self.walls.wall_velocity(i, point))
    }

    /// Keep translational and angular travel below half a cell. Include
    /// emitter reach so a fast jet sweeps intermediate locations too.
    pub(super) fn motion_steps(&self, start: f64, end: f64) -> Result<u32, SmokeError> {
        let mut distance = 0f32;
        let dt = (end - start) as f32;
        for body in self.bodies {
            let reach = body.reach();
            let mut last = body.pose(start);
            for t in [start, (start + end) * 0.5, end] {
                let pose = body.pose(t);
                if !pose.valid() {
                    return Err(SmokeError::Settings);
                }
                let speed = pose.velocity.length() + pose.angular_velocity.length() * reach;
                let chord = (last.rotation - pose.rotation)
                    .length()
                    .min((last.rotation + pose.rotation).length());
                let travel = last.position.distance(pose.position) + 2. * chord * reach;
                distance = distance.max(dt * speed).max(2. * travel);
                last = pose;
            }
        }
        let count = (distance / (0.45 * self.grid.cell)).ceil().max(1.) as u32;
        if count > 32 {
            return Err(SmokeError::Diverged);
        }
        Ok(count)
    }

    /// A voxel newly covered by a wall displaces its contents towards
    /// surviving fluid cells. Never transfer across a newly opened trailing
    /// face or leave old fuel in the volume swept out by a solid.
    pub(super) fn displace(&mut self) {
        let Some(motion) = &self.walls.motion else {
            return;
        };
        let grid = self.grid;
        grid.each(|i, p| {
            if self.walls.solid[i] == motion.previous[i] {
                return;
            }
            let gas = std::mem::replace(&mut self.medium[i], Vec4::ZERO);
            self.reaction[i] = 0.;
            if !self.walls.solid[i] || gas == Vec4::ZERO {
                return;
            }
            let speed = self.walls.wall_velocity(i, grid.world(p));
            let mut targets = [(0usize, 0f32); 6];
            let mut count = 0;
            let mut total = 0.;
            for (k, s) in grid.strides.into_iter().enumerate() {
                for (j, sign) in [(i - s, -1.), (i + s, 1.)] {
                    if self.walls.solid[j]
                        || motion.previous[j]
                        || p[k] + sign < 1.
                        || p[k] + sign >= grid.limit[k]
                    {
                        continue;
                    }
                    let w = (sign * speed[k]).max(0.);
                    targets[count] = (j, w);
                    total += w;
                    count += 1;
                }
            }
            for &(j, w) in &targets[..count] {
                let share = if total > 0. {
                    w / total
                } else {
                    1. / count as f32
                };
                // These are concentrations, not extensive quantities. A
                // moving face can fill an empty neighbour but must never
                // repeatedly compress the same hot gas at a leading edge.
                let current = self.medium[j];
                self.medium[j] = (current + gas * share).min(current.max(gas));
            }
        });
    }
}

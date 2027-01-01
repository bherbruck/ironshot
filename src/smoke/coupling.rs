//! Shared-clock gas and rigid dynamics. Contacts and transport are split
//! in time. Each pressure projection solves wall and gas velocities together.

mod exchange;
#[cfg(test)]
mod tests;

use super::{Grid, Kinematics, Plume, Sdf, SmokeError, Solver, Source, Walls};
use crate::rigid;
pub(super) use exchange::Exchange;
use glam::Vec3;
use std::time::Duration;
use thiserror::Error;

/// A gas boundary in a rigid body's center-of-mass frame. The rigid
/// collision shape may be a simpler approximation than the gas boundary.
#[derive(Clone)]
pub struct GasBody {
    /// Index returned by [rigid::World::add_body] or [rigid::World::attach].
    pub body: usize,
    /// Negative inside the solid.
    pub shape: Sdf,
    /// Bounding radius about the local origin, in meters.
    pub radius: f32,
    /// Local-space outlets, with gas velocity relative to the moving part.
    pub sources: Vec<Source>,
}

impl GasBody {
    pub fn new(body: usize, shape: Sdf, radius: f32) -> Self {
        Self {
            body,
            shape,
            radius,
            sources: Vec::new(),
        }
    }

    fn reach(&self) -> f32 {
        self.sources
            .iter()
            .map(|s| s.center.length() + s.radius)
            .fold(self.radius, f32::max)
    }
}

/// Net pressure load over the last complete tick, in world axes. A
/// stationary fixture reports the load carried by its support as well.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PressureImpulse {
    /// Linear impulse in N·s.
    pub linear: Vec3,
    /// Angular impulse about the instantaneous center of mass, in N·m·s.
    pub angular: Vec3,
}

#[derive(Debug, Error)]
pub enum CouplingError {
    #[error("rigid and gas tick rates must match and be positive")]
    Clock,
    #[error("use a positive finite gas density in kilograms per cubic meter")]
    Density,
    #[error("expected one valid gas boundary per linked body and at most 65,535 boundaries")]
    Boundary,
    #[error("gas boundary moved too far in one tick, increase both tick rates")]
    Motion,
    #[error(transparent)]
    Rigid(#[from] rigid::RigidError),
    #[error(transparent)]
    Smoke(#[from] SmokeError),
}

/// Read both solvers at the same time. Use [Self::seek] for playback
/// instead of advancing one side separately.
pub struct Coupled<'a> {
    gas: Solver<'a>,
    world: &'a rigid::World,
    rigid: rigid::Solver<'a>,
    exchange: Exchange,
    impulses: Vec<PressureImpulse>,
}

impl Plume {
    /// Let gas pressure translate and rotate rigid bodies. Link each body
    /// at most once. Unlinked bodies still participate in rigid contacts.
    /// `gas_density` is the carrier gas mass per cubic meter, independent
    /// of the smoke extinction concentration.
    pub fn coupled<'a>(
        &'a self,
        world: &'a rigid::World,
        boundaries: &'a [GasBody],
        gas_density: f32,
    ) -> Result<Coupled<'a>, CouplingError> {
        if self.ticks_per_second == 0 || self.ticks_per_second != world.ticks_per_second {
            return Err(CouplingError::Clock);
        }
        if !gas_density.is_finite() || gas_density <= 0. {
            return Err(CouplingError::Density);
        }
        let rigid = world.solver()?;
        let mut linked = vec![false; rigid.bodies().len()];
        if boundaries.is_empty() || boundaries.len() > usize::from(u16::MAX) {
            return Err(CouplingError::Boundary);
        }
        for link in boundaries {
            if link.body >= linked.len()
                || linked[link.body]
                || !link.radius.is_finite()
                || link.radius <= 0.
                || !link.reach().is_finite()
                || link.sources.iter().any(|s| !s.valid())
            {
                return Err(CouplingError::Boundary);
            }
            linked[link.body] = true;
        }
        let mut gas = self.solver()?;
        gas.coupled = boundaries;
        gas.reactive |= boundaries
            .iter()
            .flat_map(|b| &b.sources)
            .any(|s| s.fuel > 0.);
        gas.walls.allocate_motion(boundaries.len());
        let exchange = Exchange::new(gas.grid, gas_density, boundaries.len());
        let mut shot = Coupled {
            gas,
            world,
            rigid,
            exchange,
            impulses: vec![PressureImpulse::default(); linked.len()],
        };
        shot.initialize_walls()?;
        Ok(shot)
    }
}

fn pose(body: rigid::Body) -> Kinematics {
    Kinematics {
        position: body.position,
        rotation: body.rotation,
        velocity: body.velocity,
        angular_velocity: body.angular_velocity,
    }
}

impl<'a> Coupled<'a> {
    /// Read the projected flow, sample fields or call [Solver::composite].
    pub fn gas(&self) -> &Solver<'a> {
        &self.gas
    }

    /// Read rigid state, contacts or apply poses to a scene.
    pub fn rigid(&self) -> &rigid::Solver<'a> {
        &self.rigid
    }

    /// Indexed by rigid body ID. Unlinked bodies have zero load.
    pub fn impulses(&self) -> &[PressureImpulse] {
        &self.impulses
    }

    /// Advance both solvers to the last completed tick at this absolute time.
    /// Rewind by replaying from their common initial state.
    pub fn seek(&mut self, time: Duration) -> Result<(), CouplingError> {
        let target = self.gas.target_tick(time)?;
        if target < self.gas.tick {
            self.reset()?;
        }
        while self.gas.tick < target {
            if let Err(error) = self.step() {
                self.reset()?;
                return Err(error);
            }
        }
        Ok(())
    }

    fn reset(&mut self) -> Result<(), CouplingError> {
        self.rigid = self.world.solver()?;
        self.gas.reset()?;
        self.impulses.fill(PressureImpulse::default());
        self.exchange.reset();
        self.initialize_walls()
    }

    fn initialize_walls(&mut self) -> Result<(), CouplingError> {
        self.place()?;
        self.gas
            .walls
            .seal(self.gas.grid, &mut self.gas.velocity, self.gas.config.wind);
        Ok(())
    }

    fn place(&mut self) -> Result<(), CouplingError> {
        let state = self.rigid.coupled_state();
        let bodies = self
            .gas
            .coupled
            .iter()
            .map(|b| (Some(&b.shape), b.radius, pose(state[b.body])));
        self.gas.walls.place(self.gas.grid, bodies)?;
        Ok(())
    }

    fn step(&mut self) -> Result<(), CouplingError> {
        let hz = f64::from(self.world.ticks_per_second);
        let clock = |tick: u64, fraction: f64| (tick as f64 + fraction) / hz;
        self.exchange.reset();
        self.gas.stats.substeps = 0;
        let mut from = 0.;
        while from < 1. {
            if self.gas.stats.substeps == 32 {
                return Err(CouplingError::Motion);
            }
            self.gas.stats.substeps += 1;
            // Pressure can change wall velocity on each slice. Recompute
            // the travel bound before advancing the next one.
            let mut max_speed = 0_f32;
            for b in self.gas.coupled {
                if self.rigid.mobility(b.body).0 > 0. {
                    let part = self.rigid.coupled_state()[b.body];
                    let speed = part.velocity.length()
                        + b.reach() * part.angular_velocity.length()
                        + self.world.gravity.length() / hz as f32;
                    max_speed = max_speed.max(speed);
                }
            }
            // Divide remaining travel evenly. A tiny final slice would
            // amplify contact correction speeds and pay for a full extra
            // transport and pressure solve.
            let remaining = 1. - from;
            let travel = remaining * f64::from(max_speed) / hz;
            let slices = (travel / (0.45 * f64::from(self.gas.grid.cell)))
                .ceil()
                .max(1.);
            let to = if slices == 1. {
                1.
            } else {
                from + remaining / slices
            };
            if to <= from {
                return Err(CouplingError::Motion);
            }
            self.rigid.advance_slice(from..to)?;
            for (owner, b) in self.gas.coupled.iter().enumerate() {
                let (m, inertia) = self.rigid.mobility(b.body);
                self.exchange.mobility(owner, m, inertia);
                // A collision can abruptly accelerate a previously stationary
                // object. Reject an unresolved sweep rather than lose a wall.
                let old = self.gas.walls.motion.as_ref().unwrap().poses[owner];
                let new = self.rigid.coupled_state()[b.body];
                let turn = (old.rotation - new.rotation)
                    .length()
                    .min((old.rotation + new.rotation).length());
                if old.position.distance(new.position) + 2. * turn * b.reach() > self.gas.grid.cell
                {
                    return Err(CouplingError::Motion);
                }
            }
            self.place()?;
            self.gas.displace();
            if self.gas.walls.active {
                self.gas.project_with(Some(&mut self.exchange));
            }
            self.gas
                .substep(clock(self.gas.tick, from), clock(self.gas.tick, to));
            self.gas.project_with(Some(&mut self.exchange));
            self.gas.validate_fields()?;
            let motion = self.gas.walls.motion.as_ref().unwrap();
            for (owner, link) in self.gas.coupled.iter().enumerate() {
                let body = &mut self.rigid.coupled_state()[link.body];
                let v = motion.poses[owner];
                body.velocity = v.velocity;
                body.angular_velocity = v.angular_velocity;
                let load = self.exchange.impulse(owner);
                if !load.linear.is_finite() || !load.angular.is_finite() {
                    return Err(SmokeError::Diverged.into());
                }
                self.impulses[link.body] = load;
            }
            from = to;
        }
        self.rigid.finish_tick()?;
        self.gas.tick += 1;
        // Release events and scheduled impulses belong to the next tick
        // boundary and must also be visible in wall velocity queries.
        let motion = self.gas.walls.motion.as_mut().unwrap();
        for (link, k) in self.gas.coupled.iter().zip(&mut motion.poses) {
            *k = pose(self.rigid.bodies()[link.body]);
        }
        self.gas
            .walls
            .seal(self.gas.grid, &mut self.gas.velocity, self.gas.config.wind);
        Ok(())
    }
}

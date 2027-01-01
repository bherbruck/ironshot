//! Fixed-clock smoke and fire in a bounded three-dimensional air grid.
//!
//! A port of the bounded plume workflow in Bloodshot's `plume3d` and
//! `dust_solver`. Gas leaving the grid escapes. A hot source drives buoyancy,
//! and its cooling temperature controls emission. Use zero emission to model
//! smoke or steam. Fuel and oxidizer react after mixing. Signed distance
//! fields supply impermeable walls for transport and pressure projection.
//! Use [Plume::solver_with_motion] for rotating or translating obstacles
//! and local outlets. See `examples/moving_smoke.rs` for a rotary burner.
//! Use [Plume::coupled] to let gas pressure move and spin rigid parts.
//!
//! Call [Frame::enable_linear](crate::Frame::enable_linear) before rendering
//! opaque geometry, then [Solver::composite] before display post-processing.
//! Set [Source::fuel] above zero and [Source::heat] above [Combustion::ignition]
//! to ignite the jet. [Source::premix] controls how much oxidizer travels with
//! the injected fuel. The example `examples/plume.rs` shares one metal probe
//! between the flow domain and the visible scene.

mod combustion;
mod coupling;
mod grid;
mod motion;
#[cfg(test)]
mod moving_tests;
mod render;
#[cfg(test)]
mod tests;
mod walls;

use std::time::Duration;

use glam::{Vec3, Vec4};
use thiserror::Error;

use crate::geometry::sdf::Sdf;
pub use combustion::Combustion;
pub use coupling::{Coupled, CouplingError, GasBody, PressureImpulse};
use grid::Grid;
pub use motion::{Kinematics, MovingBody};
pub use render::Volume;
use walls::Walls;

#[derive(Debug, Error)]
pub enum SmokeError {
    #[error("expected a finite grid of 4..=512 cells per axis and at most 2,097,152 cells")]
    Grid,
    #[error("invalid plume physics or source parameters")]
    Settings,
    #[error("the plume solver exceeded its clock or numerical range")]
    Diverged,
    #[error("enable linear RGB before rendering the scene")]
    MissingLinear,
    #[error("invalid camera, lighting or volume settings")]
    Render,
}

/// A spherical injection region. Positions and velocities use world units
/// and seconds. Heat and smoke density are independent nonnegative scalars.
#[derive(Clone, Copy, Debug)]
pub struct Source {
    pub center: Vec3,
    pub radius: f32,
    pub velocity: Vec3,
    pub density: f32,
    pub heat: f32,
    /// Unburned fuel concentration. Zero leaves the source nonreactive.
    pub fuel: f32,
    /// Fraction of ambient oxidizer accompanying the injected gas (0..=1).
    pub premix: f32,
    /// Lateral velocity fluctuation in world units per second.
    pub turbulence: f32,
    pub seed: u32,
    pub start: Duration,
    pub duration: Option<Duration>,
}

impl Default for Source {
    fn default() -> Self {
        Self {
            center: Vec3::Y * 0.16,
            radius: 0.15,
            velocity: Vec3::Y * 1.5,
            density: 2.5,
            heat: 1.0,
            fuel: 0.0,
            premix: 1.0,
            turbulence: 0.85,
            seed: 17,
            start: Duration::ZERO,
            duration: None,
        }
    }
}

impl Source {
    fn valid(&self) -> bool {
        self.center.is_finite()
            && self.velocity.is_finite()
            && self.radius.is_finite()
            && self.radius > 0.
            && (0.0..=1.).contains(&self.premix)
            && [self.heat, self.density, self.turbulence, self.fuel]
                .into_iter()
                .all(|v| v.is_finite() && v >= 0.)
    }
}

/// Open air domain with isotropic cells. The first cell center is half a
/// cell above `min` on each axis. All sources share the same velocity field.
#[derive(Clone)]
pub struct Plume {
    pub min: Vec3,
    pub cells: [u32; 3],
    pub cell_size: f32,
    pub ticks_per_second: u16,
    pub pressure_iterations: u8,
    pub sources: Vec<Source>,
    /// Negative-inside static obstacles in world space. Cells are classified
    /// at their centers. Make walls at least one cell thick.
    pub obstacles: Vec<Sdf>,
    pub combustion: Combustion,
    pub wind: Vec3,
    /// Upward acceleration per unit of heat.
    pub buoyancy: f32,
    /// Exponential heat, smoke and velocity decay rates per second.
    pub cooling: f32,
    pub dissipation: f32,
    pub drag: f32,
    /// Strength of vorticity confinement. Zero disables it.
    pub vorticity: f32,
}

impl std::fmt::Debug for Plume {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plume")
            .field("min", &self.min)
            .field("cells", &self.cells)
            .field("cell_size", &self.cell_size)
            .field("sources", &self.sources)
            .field("obstacle_count", &self.obstacles.len())
            .field("combustion", &self.combustion)
            .finish_non_exhaustive()
    }
}

impl Default for Plume {
    fn default() -> Self {
        Self {
            min: Vec3::new(-0.72, 0.0, -0.72),
            cells: [32, 56, 32],
            cell_size: 0.045,
            ticks_per_second: 48,
            pressure_iterations: 14,
            sources: vec![Source::default()],
            obstacles: Vec::new(),
            combustion: Combustion::default(),
            wind: Vec3::ZERO,
            buoyancy: 9.0,
            cooling: 2.8,
            dissipation: 0.45,
            drag: 0.35,
            vorticity: 7.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub velocity: Vec3,
    pub density: f32,
    pub heat: f32,
    pub fuel: f32,
    pub oxidizer: f32,
    /// Fuel consumed per second during the most recent substep.
    pub reaction_rate: f32,
}

/// Final pressure projection of the last completed tick. RMS velocity
/// divergence is measured in inverse seconds over open air cells after
/// subtracting the prescribed expansion from combustion.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PressureStats {
    pub substeps: u32,
    pub solid_cells: usize,
    pub divergence_before: f32,
    pub divergence_after: f32,
}

/// Persistent simulation storage for one playback cursor. No per-tick allocation.
pub struct Solver<'a> {
    config: &'a Plume,
    grid: Grid,
    walls: Walls,
    bodies: &'a [MovingBody],
    coupled: &'a [GasBody],
    stats: PressureStats,
    reaction: Vec<f32>,
    reactive: bool,
    tick: u64,
    velocity: Vec<Vec3>,
    medium: Vec<Vec4>,
    next_v: Vec<Vec3>,
    next_m: Vec<Vec4>,
    corrected: Vec<Vec4>,
    divergence: Vec<f32>,
    pressure: Vec<f32>,
}

impl Plume {
    pub fn solver(&self) -> Result<Solver<'_>, SmokeError> {
        let grid = Grid::new(self)?;
        let invalid = |x: f32| x < 0.0 || !x.is_finite();
        if self.ticks_per_second == 0
            || self.pressure_iterations == 0
            || !self.wind.is_finite()
            || !self.combustion.valid()
            || !self.buoyancy.is_finite()
            || [self.cooling, self.dissipation, self.drag, self.vorticity]
                .into_iter()
                .any(invalid)
            || self.sources.iter().any(|s| !s.valid())
        {
            return Err(SmokeError::Settings);
        }
        let len = grid.len;
        let mut solver = Solver {
            config: self,
            grid,
            walls: Walls::new(grid, self)?,
            bodies: &[],
            coupled: &[],
            stats: PressureStats::default(),
            reaction: vec![0.0; len],
            reactive: self.sources.iter().any(|s| s.fuel > 0.0),
            tick: 0,
            velocity: vec![Vec3::ZERO; len],
            medium: vec![Vec4::ZERO; len],
            next_v: vec![Vec3::ZERO; len],
            next_m: vec![Vec4::ZERO; len],
            corrected: vec![Vec4::ZERO; len],
            pressure: vec![0.0; len],
            divergence: vec![0.0; len],
        };
        solver.walls.seal(grid, &mut solver.velocity, self.wind);
        Ok(solver)
    }
}

impl Solver<'_> {
    fn target_tick(&self, time: Duration) -> Result<u64, SmokeError> {
        let hz = u128::from(self.config.ticks_per_second);
        u64::try_from(((time.as_nanos() + 1) * hz - 1) / 1_000_000_000)
            .map_err(|_| SmokeError::Diverged)
    }

    /// Advance to the last completed tick. Rewinding resets the fields and
    /// replays from zero, so no previous frame can affect the requested pose.
    pub fn seek(&mut self, time: Duration) -> Result<(), SmokeError> {
        let target = self.target_tick(time)?;
        if target < self.tick {
            self.reset()?;
        }
        while self.tick < target {
            if let Err(error) = self.step() {
                self.reset()?;
                return Err(error);
            }
            self.tick += 1;
        }
        Ok(())
    }

    pub fn pressure_stats(&self) -> Option<PressureStats> {
        (self.tick > 0).then_some(self.stats)
    }

    pub fn sample(&self, position: Vec3) -> Sample {
        let p = self.grid.local(position);
        if let Some(velocity) = self.obstacle_velocity(position) {
            return Sample {
                velocity,
                density: 0.0,
                heat: 0.0,
                fuel: 0.0,
                oxidizer: 0.0,
                reaction_rate: 0.0,
            };
        }
        let m = self.walls.sample_gas(self.grid, &self.medium, p);
        Sample {
            velocity: self.grid.flow(&self.velocity, p) + self.config.wind,
            density: m.x,
            heat: m.y,
            fuel: m.z,
            oxidizer: (self.config.combustion.ambient_oxidizer - m.w).max(0.0),
            reaction_rate: self.grid.sample(&self.reaction, p),
        }
    }

    fn reset(&mut self) -> Result<(), SmokeError> {
        self.tick = 0;
        self.velocity.fill(Vec3::ZERO);
        self.medium.fill(Vec4::ZERO);
        self.next_v.fill(Vec3::ZERO);
        self.next_m.fill(Vec4::ZERO);
        self.reaction.fill(0.0);
        self.stats = PressureStats::default();
        self.walls.move_to(self.grid, self.bodies, 0.)?;
        self.walls
            .seal(self.grid, &mut self.velocity, self.config.wind);
        Ok(())
    }

    fn step(&mut self) -> Result<(), SmokeError> {
        let start = self.seconds();
        let end = (self.tick + 1) as f64 / f64::from(self.config.ticks_per_second);
        let count = self.motion_steps(start, end)?;
        self.stats.substeps = count;
        let mut from = start;
        for j in 1..=count {
            let to = if j == count {
                end
            } else {
                start + (end - start) * f64::from(j) / f64::from(count)
            };
            if !self.bodies.is_empty() {
                self.walls.move_to(self.grid, self.bodies, to)?;
                self.displace();
                // Project before tracing to move the gas out of the way
                // of this pose, then project the freshly advected field.
                if self.walls.active {
                    self.project();
                }
            }
            self.substep(from, to);
            self.project();
            self.validate_fields()?;
            from = to;
        }
        Ok(())
    }

    fn validate_fields(&self) -> Result<(), SmokeError> {
        if self.velocity.iter().any(|v| !v.is_finite())
            || self.medium.iter().any(|v| !v.is_finite())
            || self.reaction.iter().any(|v| !v.is_finite())
        {
            return Err(SmokeError::Diverged);
        }
        Ok(())
    }

    fn substep(&mut self, start: f64, end: f64) {
        let c = self.config;
        let dt = (end - start) as f32;
        let scale = dt / c.cell_size;
        let decay = Vec4::new(
            (-c.dissipation * dt).exp(),
            (-c.cooling * dt).exp(),
            1.0,
            1.0,
        );
        let drag = (-c.drag * dt).exp();
        let grid = self.grid;
        self.next_v.fill(Vec3::ZERO);
        self.next_m.fill(Vec4::ZERO);
        let trace = |i: usize, p: Vec3, h: f32| {
            let mid = self.walls.clip(
                grid,
                p,
                p - (grid.centered(&self.velocity, i) + c.wind) * (h * 0.5),
            );
            let from = self
                .walls
                .clip(grid, p, p - (grid.flow(&self.velocity, mid) + c.wind) * h);
            // Past the open edge use incoming air. Interpolating through
            // a ghost layer could otherwise reach behind a wall that
            // terminates exactly on the boundary.
            if from.min_element() < 0.5 || !from.cmple(grid.limit - 0.5).all() {
                Vec3::ZERO
            } else {
                from
            }
        };
        // Midpoint semi-Lagrangian advection of momentum and scalar fields.
        grid.each(|i, p| {
            if self.walls.solid[i] {
                return;
            }
            let from = trace(i, p, scale);
            self.next_m[i] = self.walls.sample_gas(grid, &self.medium, from);
            self.next_v[i] = grid.sample(&self.velocity, from) * drag;
        });
        // MacCormack correction limits numerical diffusion of smoke filaments.
        // Clamp the recovered value to the original donor cell's extrema.
        grid.each(|i, p| {
            let advected = self.next_m[i];
            if advected.max_element() < 1e-7 {
                self.corrected[i] = Vec4::ZERO;
                return;
            }
            let from = trace(i, p, scale);
            let back = trace(i, p, -scale);
            let recovered = self.walls.sample_gas(grid, &self.next_m, back);
            let estimate = advected + (self.medium[i] - recovered) * 0.5;
            self.corrected[i] = grid.limit_sample(&self.medium, from, estimate) * decay;
            self.next_v[i].y += self.corrected[i].y * c.buoyancy * dt;
        });
        std::mem::swap(&mut self.velocity, &mut self.next_v);
        std::mem::swap(&mut self.medium, &mut self.corrected);
        self.inject(start, end);
        if self.reactive {
            self.burn(dt);
        }
        if c.vorticity > 0.0 {
            self.confine(dt * c.vorticity);
        }
    }

    fn inject(&mut self, t: f64, end: f64) {
        let stationary = self
            .config
            .sources
            .iter()
            .map(|s| (s, Kinematics::default()));
        let moving = self
            .walls
            .motion
            .iter()
            .flat_map(|m| self.bodies.iter().zip(&m.poses))
            .flat_map(|(body, &pose)| body.sources.iter().map(move |s| (s, pose)));
        let coupled = self
            .walls
            .motion
            .iter()
            .flat_map(|m| self.coupled.iter().zip(&m.poses))
            .flat_map(|(body, &pose)| body.sources.iter().map(move |s| (s, pose)));
        for (s, pose) in stationary.chain(moving).chain(coupled) {
            let start = s.start.as_secs_f64();
            let stop = s
                .duration
                .map_or(f64::INFINITY, |d| start + d.as_secs_f64());
            let dt = (end.min(stop) - t.max(start)) as f32;
            if dt <= 0.0 {
                continue;
            }
            let phase = (t - start) as f32;
            let seed = (s.seed as f64 * 2.399963229728653 % std::f64::consts::TAU) as f32;
            let center = self.grid.local(pose.position + pose.rotation * s.center);
            let radius = s.radius / self.grid.cell;
            self.grid.each(|i, p| {
                let delta = (p - center) / radius;
                let r2 = delta.length_squared();
                if r2 >= 1.0 || self.walls.solid[i] {
                    return;
                }
                let profile = (1.0 - r2).powi(2);
                let mix = 1.0 - (-dt * 32.0 * profile).exp();
                // Disturb only the inlet. Advection carries the resulting folds.
                let delta = pose.rotation.conjugate() * delta;
                let eddy = Vec3::new(
                    (seed + phase * 12.0 + delta.z * 3.1).sin(),
                    (phase * 21.0 + delta.x * 2.7 + seed).sin() * 0.45,
                    (seed - phase * 9.0 + delta.y * 2.3).cos(),
                );
                let jet = pose.rotation * (s.velocity + s.turbulence * eddy)
                    + pose.velocity_at(self.grid.world(p));
                self.velocity[i] = self.velocity[i].lerp(jet, mix);
                let deficit = self.config.combustion.ambient_oxidizer * (1.0 - s.premix);
                self.medium[i] =
                    self.medium[i].lerp(Vec4::new(s.density, s.heat, s.fuel, deficit), mix);
            });
        }
    }

    fn confine(&mut self, strength: f32) {
        let [x, y, z] = self.grid.strides;
        self.next_v.fill(Vec3::ZERO);
        self.divergence.fill(0.0);
        self.grid.each(|i, _| {
            let dx = self.velocity[i + x] - self.velocity[i - x];
            let dy = self.velocity[i + y] - self.velocity[i - y];
            let dz = self.velocity[i + z] - self.velocity[i - z];
            let curl = Vec3::new(dy.z - dz.y, dz.x - dx.z, dx.y - dy.x) * 0.5;
            self.next_v[i] = curl;
            self.divergence[i] = curl.length();
        });
        self.grid.each(|i, _| {
            let gradient = Vec3::from_array(
                self.grid
                    .strides
                    .map(|s| self.divergence[i + s] - self.divergence[i - s]),
            );
            self.velocity[i] += gradient.normalize_or_zero().cross(self.next_v[i]) * strength;
        });
    }

    fn compute_divergence(&mut self) {
        let [x, y, z] = self.grid.strides;
        self.grid.each(|i, _| {
            let v = self.velocity[i];
            self.divergence[i] = v.x - self.velocity[i - x].x + v.y - self.velocity[i - y].y + v.z
                - self.velocity[i - z].z;
        });
    }

    fn project(&mut self) {
        self.project_with(None);
    }

    fn project_with(&mut self, mut exchange: Option<&mut coupling::Exchange>) {
        self.walls
            .seal(self.grid, &mut self.velocity, self.config.wind);
        self.compute_divergence();
        let expansion = self.config.combustion.expansion * self.grid.cell;
        if self.reactive {
            for (div, rate) in self.divergence.iter_mut().zip(&self.reaction) {
                *div -= expansion * rate;
            }
        }
        self.pressure.fill(0.0);
        let [x, y, z] = self.grid.strides;
        // Red-black SOR on the paired divergence/gradient stencil.
        // Solid faces already carry the prescribed wall flux in the RHS.
        // Exterior pressure is zero, while solid neighbours drop out of
        // both the sum and the diagonal.
        for _ in 0..self.config.pressure_iterations {
            for parity in 0..2 {
                let p = &mut self.pressure;
                self.grid.color(parity, |i| {
                    if self.walls.solid[i] {
                        return;
                    }
                    let open = f32::from(self.walls.open[i]);
                    let rhs = p[i + x] + p[i - x] + p[i + y] + p[i - y] + p[i + z] + p[i - z]
                        - self.divergence[i];
                    if open < 6.
                        && let Some(coupling) = exchange.as_deref_mut()
                    {
                        coupling.relax(&self.walls, i, open, rhs, &mut p[i]);
                    } else if open > 0. {
                        p[i] += 1.55 * (rhs / open - p[i]);
                    }
                });
            }
        }
        if let Some(coupling) = exchange {
            coupling.apply(&mut self.walls);
        }
        self.grid.each(|i, pos| {
            if self.walls.solid[i] {
                return;
            }
            let p = self.pressure[i];
            self.velocity[i] -= Vec3::new(
                self.pressure[i + x] - p,
                self.pressure[i + y] - p,
                self.pressure[i + z] - p,
            );
            if pos.x == 1.0 {
                self.velocity[i - x].x -= p;
            }
            if pos.y == 1.0 {
                self.velocity[i - y].y -= p;
            }
            if pos.z == 1.0 {
                self.velocity[i - z].z -= p;
            }
        });
        self.walls
            .seal(self.grid, &mut self.velocity, self.config.wind);
        let mut before = 0.;
        let mut after = 0.;
        let mut count = 0usize;
        self.stats.solid_cells = 0;
        self.grid.each(|i, _| {
            if self.walls.solid[i] {
                self.stats.solid_cells += 1;
                return;
            }
            let v = self.velocity[i];
            let div = v.x - self.velocity[i - x].x + v.y - self.velocity[i - y].y + v.z
                - self.velocity[i - z].z;
            before += f64::from(self.divergence[i]).powi(2);
            after += f64::from(div - expansion * self.reaction[i]).powi(2);
            count += 1;
        });
        let scale = self.grid.cell * (count.max(1) as f32).sqrt();
        self.stats.divergence_before = before.sqrt() as f32 / scale;
        self.stats.divergence_after = after.sqrt() as f32 / scale;
    }
}

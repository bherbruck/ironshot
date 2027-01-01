//! Fixed-clock smoke and fire in a bounded three-dimensional air grid.
//!
//! A port of the bounded plume workflow in Bloodshot's `plume3d` and
//! `dust_solver`. Gas leaving the grid escapes. A hot source drives buoyancy,
//! and its cooling temperature controls emission. Use zero emission to model
//! smoke or steam. Fuel and oxidizer react after mixing. Static signed distance
//! fields supply impermeable walls for transport and pressure projection.
//!
//! Call [Frame::enable_linear](crate::Frame::enable_linear) before rendering
//! opaque geometry, then [Solver::composite] before display post-processing.
//! Set [Source::fuel] above zero and [Source::heat] above [Combustion::ignition]
//! to ignite the jet. [Source::premix] controls how much oxidizer travels with
//! the injected fuel. The example `examples/plume.rs` shares one metal probe
//! between the flow domain and the visible scene.

mod combustion;
mod grid;
mod render;
#[cfg(test)]
mod tests;
mod walls;

use std::time::Duration;

use glam::{Vec3, Vec4};
use thiserror::Error;

use crate::geometry::sdf::Sdf;
pub use combustion::Combustion;
use grid::Grid;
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
    /// Fuel consumed per second during the most recent tick.
    pub reaction_rate: f32,
}

/// Persistent simulation storage for one playback cursor. No per-tick allocation.
pub struct Solver<'a> {
    config: &'a Plume,
    grid: Grid,
    walls: Walls,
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
    next_p: Vec<f32>,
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
            || self.sources.iter().any(|s| {
                !s.center.is_finite()
                    || !s.velocity.is_finite()
                    || !s.radius.is_finite()
                    || s.radius <= 0.0
                    || !(0.0..=1.0).contains(&s.premix)
                    || [s.heat, s.density, s.turbulence, s.fuel]
                        .into_iter()
                        .any(invalid)
            })
        {
            return Err(SmokeError::Settings);
        }
        let len = grid.len;
        let mut solver = Solver {
            config: self,
            grid,
            walls: Walls::new(grid, self)?,
            reaction: vec![0.0; len],
            reactive: self.sources.iter().any(|s| s.fuel > 0.0),
            tick: 0,
            velocity: vec![Vec3::ZERO; len],
            medium: vec![Vec4::ZERO; len],
            next_v: vec![Vec3::ZERO; len],
            next_m: vec![Vec4::ZERO; len],
            corrected: vec![Vec4::ZERO; len],
            pressure: vec![0.0; len],
            next_p: vec![0.0; len],
            divergence: vec![0.0; len],
        };
        solver.walls.seal(grid, &mut solver.velocity, self.wind);
        Ok(solver)
    }
}

impl Solver<'_> {
    /// Advance to the last completed tick. Rewinding resets the fields and
    /// replays from zero, so no previous frame can affect the requested pose.
    pub fn seek(&mut self, time: Duration) -> Result<(), SmokeError> {
        let hz = u128::from(self.config.ticks_per_second);
        let target = u64::try_from(((time.as_nanos() + 1) * hz - 1) / 1_000_000_000)
            .map_err(|_| SmokeError::Diverged)?;
        if target < self.tick {
            self.reset();
        }
        while self.tick < target {
            self.step();
            if self.velocity.iter().any(|v| !v.is_finite())
                || self.medium.iter().any(|v| !v.is_finite())
            {
                self.reset();
                return Err(SmokeError::Diverged);
            }
            self.tick += 1;
        }
        Ok(())
    }

    pub fn sample(&self, position: Vec3) -> Sample {
        let p = self.grid.local(position);
        if self.walls.contains(self.grid, p) {
            return Sample {
                velocity: Vec3::ZERO,
                density: 0.0,
                heat: 0.0,
                fuel: 0.0,
                oxidizer: 0.0,
                reaction_rate: 0.0,
            };
        }
        let m = self.walls.sample_gas(self.grid, &self.medium, p);
        Sample {
            velocity: self.grid.sample(&self.velocity, p) + self.config.wind,
            density: m.x,
            heat: m.y,
            fuel: m.z,
            oxidizer: (self.config.combustion.ambient_oxidizer - m.w).max(0.0),
            reaction_rate: self.grid.sample(&self.reaction, p),
        }
    }

    fn reset(&mut self) {
        self.tick = 0;
        self.velocity.fill(Vec3::ZERO);
        self.medium.fill(Vec4::ZERO);
        self.next_v.fill(Vec3::ZERO);
        self.next_m.fill(Vec4::ZERO);
        self.reaction.fill(0.0);
        self.walls
            .seal(self.grid, &mut self.velocity, self.config.wind);
    }

    fn step(&mut self) {
        let c = self.config;
        let dt = 1.0 / f32::from(c.ticks_per_second);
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
        let trace = |i: usize, p: Vec3, h: f32| {
            let mid = self
                .walls
                .clip(grid, p, p - (self.velocity[i] + c.wind) * (h * 0.5));
            self.walls
                .clip(grid, p, p - (grid.sample(&self.velocity, mid) + c.wind) * h)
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
        self.inject();
        if self.reactive {
            self.burn(dt);
        }
        if c.vorticity > 0.0 {
            self.confine(dt * c.vorticity);
        }
        self.project();
    }

    fn inject(&mut self) {
        let hz = f64::from(self.config.ticks_per_second);
        let t = self.tick as f64 / hz;
        for s in &self.config.sources {
            let start = s.start.as_secs_f64();
            let stop = s
                .duration
                .map_or(f64::INFINITY, |d| start + d.as_secs_f64());
            let dt = ((t + 1.0 / hz).min(stop) - t.max(start)) as f32;
            if dt <= 0.0 {
                continue;
            }
            let phase = (t - start) as f32;
            let seed = (s.seed as f64 * 2.399963229728653 % std::f64::consts::TAU) as f32;
            let center = self.grid.local(s.center);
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
                let eddy = Vec3::new(
                    (seed + phase * 12.0 + delta.z * 3.1).sin(),
                    (phase * 21.0 + delta.x * 2.7 + seed).sin() * 0.45,
                    (seed - phase * 9.0 + delta.y * 2.3).cos(),
                );
                self.velocity[i] = self.velocity[i].lerp(s.velocity + s.turbulence * eddy, mix);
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
        self.next_p.fill(0.0);
        let [x, y, z] = self.grid.strides;
        // Paired backward divergence and forward gradient yield exactly
        // the seven-point Poisson stencil. Exterior pressure stays at zero.
        for _ in 0..self.config.pressure_iterations {
            let p = &self.pressure;
            self.grid.each(|i, _| {
                if self.walls.solid[i] || self.walls.open[i] == 0 {
                    return;
                }
                self.next_p[i] = (p[i + x] + p[i - x] + p[i + y] + p[i - y] + p[i + z] + p[i - z]
                    - self.divergence[i])
                    / f32::from(self.walls.open[i]);
            });
            std::mem::swap(&mut self.pressure, &mut self.next_p);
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
    }
}

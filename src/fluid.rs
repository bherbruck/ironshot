//! Deterministic pouring and splashes for product shots.
//!
//! [Liquid::solver] uses position-based particle contacts for a quick preview.
//! [Liquid::flip_solver] adds a staggered velocity grid, pressure projection
//! and optional spray. Both use equal-mass markers, cohesion and viscous
//! velocity exchange. Units are metres and seconds. Use signed distance
//! fields for solid objects inside the tank.
//!
//! ```
//! use ironshot::{Instance, Material, Scene, fluid::{Emitter, Liquid}};
//! use std::time::Duration;
//!
//! let mut water = Liquid::default();
//! water.emitters.push(Emitter::default());
//! let mut solver = water.solver()?;
//! let mut scene = Scene::default();
//! solver.seek(Duration::from_millis(300))?;
//! if let Some(surface) = solver.mesh(water.spacing * 0.5)? {
//!     let glass = Material { transmission: 1.0, base_ior: 1.333, roughness: 0.08,
//!                            ..Material::default() };
//!     scene.push(Instance::new(surface, glass));
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod flip;
mod neighbors;
mod surface;
#[cfg(test)]
mod tests;
mod volume;

use std::time::Duration;

use glam::Vec3;
use thiserror::Error;

use crate::geometry::{GeometryError, sdf::Sdf};
pub use flip::{Flip, ProjectionStats, Spray};
use neighbors::Neighbors;

#[derive(Debug, Error)]
pub enum FluidError {
    #[error("invalid tank, particle, emitter or solver parameters")]
    Settings,
    #[error("liquid exceeds the configured particle budget")]
    Budget,
    #[error("too many overlapping particles, spread out the emitter or reduce its rate")]
    Crowded,
    #[error("liquid step too large, increase ticks_per_second or reduce velocity")]
    Step,
    #[error("nonfinite liquid state or obstacle field")]
    NonFinite,
    #[error("choose a positive voxel width no larger than half the particle spacing")]
    Voxel,
    #[error(transparent)]
    Surface(#[from] GeometryError),
}

/// Equal-mass fluid marker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    pub position: Vec3,
    pub velocity: Vec3,
}

/// A circular nozzle perpendicular to its velocity. The integer emission
/// clock starts at `start` and runs for `duration`, independent of frame rate.
#[derive(Clone, Copy, Debug)]
pub struct Emitter {
    pub center: Vec3,
    pub velocity: Vec3,
    pub radius: f32,
    pub start: Duration,
    pub duration: Duration,
    /// Droplets per second.
    pub rate: u32,
    pub seed: u32,
}

impl Default for Emitter {
    fn default() -> Self {
        Self {
            center: Vec3::new(-0.065, 0.25, 0.0),
            velocity: Vec3::new(0.28, -1.2, 0.0),
            radius: 0.0175,
            start: Duration::ZERO,
            duration: Duration::from_secs(1),
            rate: 540,
            seed: 0,
        }
    }
}

const NS: u128 = 1_000_000_000;

impl Emitter {
    fn count(&self, tick: u64, hz: u16) -> u128 {
        // Stay on the rational tick clock. Rounding a tick to nanoseconds
        // before multiplying by the rate would periodically skip one birth.
        let hz = u128::from(hz);
        let elapsed = (u128::from(tick) * NS)
            .saturating_sub(self.start.as_nanos() * hz)
            .min(self.duration.as_nanos() * hz);
        elapsed * u128::from(self.rate) / (NS * hz)
    }

    fn emit(&self, index: u32) -> Particle {
        // Low-discrepancy disk samples: stratify area with a base-2 radical
        // inverse and rotate successive drops by the golden angle.
        let n = index.wrapping_add(self.seed);
        let radius = self.radius * ((n.reverse_bits() as f64 + 0.5) / 4294967296.0).sqrt() as f32;
        let (sin, cos) = (f64::from(n) * 2.399963229728653).sin_cos();
        let (u, v) = self.velocity.normalize().any_orthonormal_pair();
        Particle {
            position: self.center + radius * (u * cos as f32 + v * sin as f32),
            velocity: self.velocity,
        }
    }
}

/// Closed, axis-aligned tank. Use a taller tank if the splash should rise
/// above the visible container. Add obstacles for interior product geometry.
#[derive(Clone)]
pub struct Liquid {
    pub min: Vec3,
    pub max: Vec3,
    pub spacing: f32,
    pub gravity: Vec3,
    /// Pairwise velocity equilibration rate per second.
    pub viscosity: f32,
    /// Attraction acceleration per neighboring particle in m/s².
    pub cohesion: f32,
    pub ticks_per_second: u16,
    pub iterations: u8,
    pub max_particles: u32,
    pub particles: Vec<Particle>,
    pub emitters: Vec<Emitter>,
    /// Negative-inside solid distance fields, in simulation coordinates.
    pub obstacles: Vec<Sdf>,
}

impl Default for Liquid {
    fn default() -> Self {
        Self {
            min: Vec3::new(-0.15, 0.0, -0.15),
            max: Vec3::new(0.15, 0.35, 0.15),
            spacing: 0.012,
            gravity: Vec3::NEG_Y * 9.81,
            viscosity: 14.0,
            cohesion: 2.0,
            ticks_per_second: 240,
            iterations: 3,
            max_particles: 500_000,
            particles: Vec::new(),
            emitters: Vec::new(),
            obstacles: Vec::new(),
        }
    }
}

impl Liquid {
    pub fn solver(&self) -> Result<Solver<'_>, FluidError> {
        let radius = Vec3::splat(self.spacing * 0.5);
        let inside = |p: Vec3| p.cmpge(self.min + radius).all() && p.cmple(self.max - radius).all();
        if !self.min.is_finite()
            || !self.max.is_finite()
            || !(self.max - self.min).cmpgt(radius * 2.0).all()
            || !self.spacing.is_finite()
            || self.spacing <= 0.0
            || !self.gravity.is_finite()
            || self.ticks_per_second == 0
            || self.iterations == 0
            || [self.viscosity, self.cohesion]
                .iter()
                .any(|v| !v.is_finite() || *v < 0.0)
            || self
                .particles
                .iter()
                .any(|p| !inside(p.position) || !p.velocity.is_finite())
            || self.emitters.iter().any(|e| {
                let Some(axis) = e.velocity.try_normalize() else {
                    return true;
                };
                let extent = (Vec3::ONE - axis * axis).max(Vec3::ZERO).sqrt() * e.radius;
                !inside(e.center - extent) || !inside(e.center + extent) || e.radius < 0.0
            })
        {
            return Err(FluidError::Settings);
        }
        if self.particles.len() > self.max_particles as usize {
            return Err(FluidError::Budget);
        }
        let mut solver = Solver {
            liquid: self,
            particles: Vec::new(),
            tick: 0,
            before: Vec::new(),
            neighbors: Neighbors::default(),
            grid: None,
        };
        solver.reset()?;
        Ok(solver)
    }

    /// Build a PIC/FLIP playhead. The pressure grid and static boundaries
    /// are allocated once and reused on every tick and rewind.
    pub fn flip_solver(&self, options: Flip) -> Result<Solver<'_>, FluidError> {
        let mut solver = self.solver()?;
        solver.grid = Some(flip::Grid::new(self, options)?);
        Ok(solver)
    }

    fn constrain(&self, p: &mut Vec3) -> Result<(), FluidError> {
        let r = self.spacing * 0.5;
        for obstacle in &self.obstacles {
            let distance = obstacle.distance(*p);
            if !distance.is_finite() {
                return Err(FluidError::NonFinite);
            }
            if distance < r {
                let grad = |axis: Vec3| {
                    let dx = axis * (r * 0.05);
                    obstacle.distance(*p + dx) - obstacle.distance(*p - dx)
                };
                let normal = Vec3::new(grad(Vec3::X), grad(Vec3::Y), grad(Vec3::Z));
                if !normal.is_finite() {
                    return Err(FluidError::NonFinite);
                }
                *p += normal.normalize_or(Vec3::Y) * (r - distance);
            }
        }
        *p = p.clamp(self.min + Vec3::splat(r), self.max - Vec3::splat(r));
        Ok(())
    }
}

/// One playhead with cached spatial buckets and constraint scratch storage.
pub struct Solver<'a> {
    liquid: &'a Liquid,
    particles: Vec<Particle>,
    tick: u64,
    before: Vec<Vec3>,
    neighbors: Neighbors,
    grid: Option<flip::Grid>,
}

impl Solver<'_> {
    pub fn particles(&self) -> &[Particle] {
        &self.particles
    }

    /// Last pressure substep, or None before the first projection.
    pub fn projection(&self) -> Option<ProjectionStats> {
        self.grid.as_ref()?.stats
    }

    /// Secondary visual tracers. These do not contribute to liquid volume.
    pub fn spray(&self) -> &[Spray] {
        self.grid.as_ref().map_or(&[], |grid| &grid.spray)
    }

    /// Cubic metres represented by the markers, assuming initial cubic
    /// packing at the specified spacing. Mesh volume depends on sampling.
    pub fn marker_volume(&self) -> f64 {
        self.particles.len() as f64 * f64::from(self.liquid.spacing).powi(3)
    }

    fn reset(&mut self) -> Result<(), FluidError> {
        self.tick = 0;
        if let Some(grid) = &mut self.grid {
            grid.reset();
        }
        self.particles.clone_from(&self.liquid.particles);
        // Correct initial penetration before measuring displacements so
        // projection out of a solid does not become a spurious impulse.
        for particle in &mut self.particles {
            self.liquid.constrain(&mut particle.position)?;
        }
        Ok(())
    }

    /// Advance to the last completed physics tick. Earlier requests replay
    /// from the initial state, so evaluating frames out of order is repeatable.
    pub fn seek(&mut self, time: Duration) -> Result<(), FluidError> {
        let hz = self.liquid.ticks_per_second;
        // Invert the floor used by animation::FrameRate::time.
        let target = u64::try_from(((time.as_nanos() + 1) * u128::from(hz) - 1) / NS)
            .map_err(|_| FluidError::Step)?;
        let total = self.liquid.emitters.iter().try_fold(
            self.liquid.particles.len() as u128,
            |sum, e| {
                sum.checked_add(e.count(target, hz))
                    .filter(|&n| n <= u128::from(self.liquid.max_particles))
                    .ok_or(FluidError::Budget)
            },
        )?;
        if target < self.tick {
            self.reset()?;
        }
        if total == 0 {
            self.tick = target;
        }
        while self.tick < target {
            if let Err(err) = self.step() {
                self.reset()?;
                return Err(err);
            }
            self.tick += 1;
        }
        Ok(())
    }

    fn step(&mut self) -> Result<(), FluidError> {
        let hz = self.liquid.ticks_per_second;
        let dt = 1.0 / f32::from(hz);
        for nozzle in &self.liquid.emitters {
            for i in nozzle.count(self.tick, hz)..nozzle.count(self.tick + 1, hz) {
                let mut p = nozzle.emit(i as u32);
                self.liquid.constrain(&mut p.position)?;
                self.particles.push(p);
            }
        }
        let speed = self
            .particles
            .iter()
            .map(|p| p.velocity.length())
            .fold(0.0, f32::max)
            + self.liquid.gravity.length() * dt;
        let steps = (speed * dt / (0.65 * self.liquid.spacing)).ceil().max(1.0) as u32;
        if steps > 32 {
            return Err(FluidError::Step);
        }
        for _ in 0..steps {
            self.substep(dt / steps as f32)?;
        }
        Ok(())
    }

    fn substep(&mut self, dt: f32) -> Result<(), FluidError> {
        let spacing = self.liquid.spacing;
        self.before.clear();
        for p in &mut self.particles {
            self.before.push(p.position);
            p.velocity += self.liquid.gravity * dt;
        }
        if let Some(grid) = &mut self.grid {
            grid.advance(self.liquid, &mut self.particles, dt)?;
        } else {
            for p in &mut self.particles {
                p.position += p.velocity * dt;
            }
        }
        self.neighbors.build(&self.particles, spacing * 1.6)?;
        for _ in 0..self.liquid.iterations {
            for &[i, j] in &self.neighbors.pairs {
                let delta = self.particles[j].position - self.particles[i].position;
                let d2 = delta.length_squared();
                if d2 < spacing * spacing {
                    let axis = if (i ^ j).is_multiple_of(2) {
                        Vec3::X
                    } else {
                        Vec3::Z
                    };
                    let correction = delta.normalize_or(axis) * (0.5 * (spacing - d2.sqrt()));
                    self.particles[i].position -= correction;
                    self.particles[j].position += correction;
                }
            }
            for p in &mut self.particles {
                let trial = p.position;
                self.liquid.constrain(&mut p.position)?;
                if self.grid.is_some() {
                    // Redistributing nearby markers must not inject energy.
                    // Remove only inward impact velocity at a solid.
                    let normal = (p.position - trial).normalize_or_zero();
                    p.velocity -= normal * normal.dot(p.velocity).min(0.);
                }
            }
        }
        if self.grid.is_none() {
            for (p, &old) in self.particles.iter_mut().zip(&self.before) {
                p.velocity = (p.position - old) / dt;
            }
        }
        let viscosity = 0.5 * (1.0 - (-self.liquid.viscosity * dt).exp());
        for &[i, j] in &self.neighbors.pairs {
            let a = self.particles[i];
            let b = self.particles[j];
            let delta = b.position - a.position;
            let distance = delta.length();
            let w = ((1.6 - distance / spacing) / 0.6).clamp(0.0, 1.0);
            let attraction =
                delta.normalize_or_zero() * (self.liquid.cohesion * dt * w * (1.0 - w) * 4.0);
            let impulse = attraction + (b.velocity - a.velocity) * (viscosity * w);
            self.particles[i].velocity += impulse;
            self.particles[j].velocity -= impulse;
        }
        if self
            .particles
            .iter()
            .any(|p| !p.position.is_finite() || !p.velocity.is_finite())
        {
            return Err(FluidError::NonFinite);
        }
        Ok(())
    }
}

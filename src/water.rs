//! Shallow water on a variable bed, impact spray and a porous wet film.
//!
//! Coordinates are in metres on the XZ plane. Positive Y is up. Arrays
//! run across X first, then Z. All fields are cell-centred.
//!
//! ```
//! use ironshot::water::{ShallowWater, Impact};
//! use std::time::Duration;
//!
//! let water = ShallowWater {
//!     impacts: vec![Impact::default()],
//!     ..Default::default()
//! };
//! let mut shot = water.solver()?;
//! shot.seek(Duration::from_millis(120))?;
//! let ripples = shot.surface_mesh(0.0001)?.unwrap();
//! let spray = shot.spray_mesh()?;
//! let stains = shot.wetness_map()?;
//! # Ok::<(), ironshot::water::WaterError>(())
//! ```

mod flow;
mod splash;
mod surface;
#[cfg(test)]
mod tests;

use std::time::Duration;

use crate::{MeshError, geometry::GeometryError, texture::TextureError};
use glam::{Vec2, Vec3, vec2};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum WaterError {
    #[error("invalid shallow water grid, fields or physical parameters")]
    Settings,
    #[error("invalid splash event or total droplet budget over 100,000")]
    Impact,
    #[error("simulation exceeded the time or stability budget")]
    Step,
    #[error(transparent)]
    Mesh(#[from] MeshError),
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    #[error(transparent)]
    Texture(#[from] TextureError),
}

/// Surface hold-up and porous transport. Set all coefficients to zero
/// with [WetFilm::default] for a sealed bed.
#[derive(Clone, Copy, Debug, Default)]
pub struct WetFilm {
    /// Maximum immobile surface layer in metres before run-off.
    pub retention: f32,
    /// Pore storage in metres of equivalent water depth.
    pub capacity: f32,
    /// Surface-to-pore transfer rate in inverse seconds.
    pub absorption: f32,
    /// Diffusion of absorbed moisture, square metres per second.
    pub diffusivity: f32,
    /// Evaporation from the film and pore storage, metres per second.
    pub evaporation: f32,
    /// Optional downhill drift of retained film in metres per second.
    /// For a vertical UV plate, use positive Z (the second component).
    pub drift: Vec2,
}

/// A measured or authored liquid impact. The incoming volume is split
/// between the initial footprint and deterministic ballistic droplets.
#[derive(Clone, Copy, Debug)]
pub struct Impact {
    pub at: Duration,
    pub center: Vec2,
    /// Footprint radius in metres.
    pub radius: f32,
    /// Incoming cubic metres. One millilitre is 1e-6.
    pub volume: f32,
    pub velocity: Vec3,
    /// Fraction of the incoming volume launched back into the air.
    pub spray: f32,
    pub droplets: u16,
    pub seed: u32,
}

impl Default for Impact {
    fn default() -> Self {
        Self {
            at: Duration::ZERO,
            center: Vec2::ZERO,
            radius: 0.055,
            volume: 0.00018,
            velocity: Vec3::NEG_Y * 5.,
            spray: 0.2,
            droplets: 48,
            seed: 0,
        }
    }
}

/// Closed rectangular domain. A dry bank can flood and drain again.
/// By default the bottom is flat at 0 and water fills to `level`.
#[derive(Clone, Debug)]
pub struct ShallowWater {
    pub cells: [u16; 2],
    /// Low XZ edge, not the first cell centre.
    pub origin: Vec2,
    pub spacing: f32,
    /// Optional row-major bed elevation in metres, one per cell.
    pub bed: Vec<f32>,
    pub level: f32,
    /// Optional initial depth above the bed, overriding `level`.
    pub depth: Vec<f32>,
    pub gravity: f32,
    /// Momentum damping and foam decay in inverse seconds.
    pub drag: f32,
    pub foam_decay: f32,
    pub film: WetFilm,
    pub impacts: Vec<Impact>,
    pub ticks_per_second: u16,
}

impl Default for ShallowWater {
    fn default() -> Self {
        Self {
            cells: [96, 72],
            origin: vec2(-0.48, -0.36),
            spacing: 0.01,
            bed: Vec::new(),
            level: 0.045,
            depth: Vec::new(),
            gravity: 9.81,
            drag: 1.2,
            foam_decay: 2.5,
            film: WetFilm::default(),
            impacts: Vec::new(),
            ticks_per_second: 120,
        }
    }
}

/// Free water, surface coating and absorbed water store disjoint volumes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cell {
    /// Mobile water depth (metres).
    pub depth: f32,
    /// Horizontal velocity times mobile depth (square metres per second).
    pub discharge: Vec2,
    /// Foam tracer depth, advected with the water.
    pub foam: f32,
    pub film: f32,
    pub absorbed: f32,
}

impl Cell {
    pub fn velocity(self) -> Vec2 {
        if self.depth > 1e-6 {
            self.discharge / self.depth
        } else {
            Vec2::ZERO
        }
    }
    pub fn foam_fraction(self) -> f32 {
        (self.foam / self.depth.max(1e-8)).clamp(0., 1.)
    }
}

/// Equal-volume spray parcel within an impact.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drop {
    pub position: Vec3,
    pub velocity: Vec3,
    pub volume: f32,
}

impl Drop {
    pub fn radius(self) -> f32 {
        (self.volume * (0.75 / std::f32::consts::PI)).cbrt()
    }
}

/// Reusable timeline state. Borrowing the settings keeps them constant
/// across rewinds. Rebuild the solver after editing the event list.
pub struct Solver<'a> {
    spec: &'a ShallowWater,
    cells: Vec<Cell>,
    delta: Vec<Cell>,
    drops: Vec<Drop>,
    events: Vec<(u64, Impact)>,
    next: usize,
    tick: u64,
}

const NS: u128 = 1_000_000_000;

impl ShallowWater {
    fn count(&self) -> usize {
        usize::from(self.cells[0]) * usize::from(self.cells[1])
    }
    fn width(&self) -> usize {
        usize::from(self.cells[0])
    }
    fn bottom(&self, i: usize) -> f32 {
        self.bed.get(i).copied().unwrap_or(0.)
    }
    fn point(&self, i: usize) -> Vec2 {
        self.origin
            + self.spacing * (vec2((i % self.width()) as f32, (i / self.width()) as f32) + 0.5)
    }
    fn high(&self) -> Vec2 {
        self.origin + self.spacing * vec2(self.cells[0] as f32, self.cells[1] as f32)
    }

    pub fn solver(&self) -> Result<Solver<'_>, WaterError> {
        let count = self.count();
        let film = self.film;
        let coefficients = [
            self.drag,
            self.foam_decay,
            film.retention,
            film.capacity,
            film.absorption,
            film.diffusivity,
            film.evaporation,
        ];
        if !self.cells.iter().all(|n| (2..=1024).contains(n))
            || !self.origin.is_finite()
            || !self.high().is_finite()
            || (self.high() - self.origin).min_element() <= 0.
            || !(1e-6..=1e4).contains(&self.spacing)
            || !self.level.is_finite()
            || !self.gravity.is_finite()
            || self.gravity <= 0.
            || self.ticks_per_second == 0
            || !film.drift.is_finite()
            || coefficients.iter().any(|x| !x.is_finite() || *x < 0.)
            || (!self.bed.is_empty() && self.bed.len() != count)
            || (!self.depth.is_empty() && self.depth.len() != count)
            || self.bed.iter().any(|v| !v.is_finite())
            || self.depth.iter().any(|v| !v.is_finite() || *v < 0.)
        {
            return Err(WaterError::Settings);
        }
        let mut events = Vec::with_capacity(self.impacts.len());
        let mut drops = 0usize;
        for &impact in &self.impacts {
            drops += usize::from(impact.droplets);
            if drops > 100_000
                || !impact.center.cmpge(self.origin).all()
                || !impact.center.cmple(self.high()).all()
                || !impact.velocity.is_finite()
                || impact.velocity.y > 0.
                || !impact.radius.is_finite()
                || impact.radius <= 0.
                || !impact.volume.is_finite()
                || impact.volume <= 0.
                || !(0.0..=1.).contains(&impact.spray)
                || (impact.spray > 0. && impact.droplets == 0)
            {
                return Err(WaterError::Impact);
            }
            let tick = (impact.at.as_nanos() * u128::from(self.ticks_per_second)).div_ceil(NS);
            events.push((u64::try_from(tick).map_err(|_| WaterError::Impact)?, impact));
        }
        events.sort_by_key(|e| e.0);
        let mut solver = Solver {
            spec: self,
            cells: vec![Cell::default(); count],
            delta: vec![Cell::default(); count],
            drops: Vec::new(),
            events,
            next: 0,
            tick: 0,
        };
        solver.reset()?;
        Ok(solver)
    }
}

impl Solver<'_> {
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }
    pub fn drops(&self) -> &[Drop] {
        &self.drops
    }
    pub fn tick(&self) -> u64 {
        self.tick
    }
    /// Total remaining cubic metres, including airborne and absorbed water.
    pub fn volume(&self) -> f64 {
        let bed = self
            .cells
            .iter()
            .map(|c| f64::from(c.depth) + f64::from(c.film) + f64::from(c.absorbed))
            .sum::<f64>();
        bed * f64::from(self.spec.spacing).powi(2)
            + self.drops.iter().map(|d| f64::from(d.volume)).sum::<f64>()
    }

    pub fn reset(&mut self) -> Result<(), WaterError> {
        self.tick = 0;
        self.next = 0;
        self.drops.clear();
        for (i, c) in self.cells.iter_mut().enumerate() {
            let h = self
                .spec
                .depth
                .get(i)
                .copied()
                .unwrap_or_else(|| (self.spec.level - self.spec.bottom(i)).max(0.));
            let film = h.min(self.spec.film.retention);
            *c = Cell {
                depth: h - film,
                film,
                ..Cell::default()
            };
        }
        self.fire_events()
    }

    /// Advance to the last complete fixed tick at or before `time`. An
    /// impact fires on the first tick at or after its timestamp, including
    /// tick zero. A backward seek reconstructs the initial state and replays.
    pub fn seek(&mut self, time: Duration) -> Result<(), WaterError> {
        let target = time.as_nanos() * u128::from(self.spec.ticks_per_second) / NS;
        if target > 10_000_000 {
            return Err(WaterError::Step);
        }
        let target = target as u64;
        if target < self.tick {
            self.reset()?;
        }
        while self.tick < target {
            if let Err(err) = self.advance() {
                self.reset()?;
                return Err(err);
            }
        }
        Ok(())
    }

    fn advance(&mut self) -> Result<(), WaterError> {
        let mut remaining = 1. / self.spec.ticks_per_second as f32;
        for _ in 0..256 {
            let dt = self.stable_dt()?.min(remaining);
            if dt <= 0. || !dt.is_finite() {
                return Err(WaterError::Step);
            }
            self.flow(dt)?;
            self.fly(dt)?;
            remaining -= dt;
            if remaining <= 0. {
                self.tick += 1;
                return self.fire_events();
            }
        }
        Err(WaterError::Step)
    }
}

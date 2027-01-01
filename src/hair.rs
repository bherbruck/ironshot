//! Dynamics for tapered guides, in metres and seconds.
//!
//! Each root is attached to an animated surface. Each free control point has
//! unit mass. XPBD springs resist changes in the root direction and the
//! difference between successive tangents, preserving the authored curl.
//! A root-to-tip pass enforces segment lengths. Air drag acts twice as strongly
//! across a fibre as along it. No random forces or wall-clock sampling.
//!
//! Solid obstacles collide with guide points. Use closely spaced points
//! and small substeps for thin obstacles. Enable [FiberContacts] for
//! swept, tapered segment contacts between fibres and within each guide.
//! [Clump] constraints tether fibres along their rest arc length.
//! Tube and ribbon frames come from [geometry::strands].
//! Use [Fiber] with [crate::trace::PreparedScene::with_fiber] for
//! cylinder scattering on animated guides in the CPU tracer.
//!
//! ```
//! use ironshot::{geometry::StrandPoint, glam::Vec3, hair::Groom};
//! let guide = [0., 0.02, 0.04].map(|x| StrandPoint {
//!     position: Vec3::X * x, radius: 0.0003,
//! });
//! let mut groom = Groom::new(&[&guide])?;
//! groom.settings.wind = Vec3::Z;
//! groom.step(1. / 60.)?;
//! let mesh = groom.mesh(Default::default())?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::{
    Mesh,
    geometry::{self, GeometryError, StrandOptions, StrandPoint},
};
use glam::{Quat, Vec3};
use thiserror::Error;

mod clump;
mod contact;
mod fiber;
mod playback;
mod solver;
pub use clump::Clump;
pub use contact::{ContactStats, FiberContacts};
pub use fiber::{Fiber, FiberBsdf, FiberError, FiberResponse, FiberSample};
pub use playback::Playback;
use solver::Guide;

#[cfg(test)]
mod tests;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum HairError {
    #[error(
        "expected at least one guide with two or more finite points, distinct adjacent positions and positive radii"
    )]
    Guide,
    #[error("expected a finite position and unit rotation for each guide root")]
    Roots,
    #[error("invalid collider normal, offset, center or radius")]
    Collider,
    #[error("invalid time step, forces, solver counts or material coefficients")]
    Settings,
    #[error(
        "clump needs a unique pair of distinct guides, strength in [0, 1] and finite nonnegative compliance"
    )]
    Clump,
    #[error("invalid fibre contact settings")]
    Contacts,
    #[error("fibre contact budget exceeded, increase max_pairs or reduce local guide density")]
    ContactBudget,
    #[error("strand solver lost precision, reset before continuing")]
    Diverged,
}

/// World-space attachment. Rotation is relative to the original guide pose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Root {
    pub position: Vec3,
    pub rotation: Quat,
}

#[derive(Clone, Copy, Debug)]
pub enum Collider {
    /// Keep guide points on the positive side of a plane with a unit normal.
    /// The plane satisfies `normal.dot(position) == offset`.
    Plane {
        normal: Vec3,
        offset: f32,
    },
    Sphere {
        center: Vec3,
        radius: f32,
    },
}

impl Collider {
    fn valid(self) -> bool {
        match self {
            Self::Plane { normal, offset } => normal.is_normalized() && offset.is_finite(),
            Self::Sphere { center, radius } => {
                center.is_finite() && radius.is_finite() && radius > 0.
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// Acceleration in m/s².
    pub gravity: Vec3,
    /// Air velocity in m/s. Can be animated between steps.
    pub wind: Vec3,
    /// Cross-flow velocity relaxation rate, in inverse seconds.
    pub drag: f32,
    /// Internal velocity damping rate, in inverse seconds.
    pub damping: f32,
    /// Mass-normalized compliance in s². Zero gives the stiffest bend.
    pub bend_compliance: f32,
    /// Compliance of the first span relative to its moving attachment, in s².
    pub root_compliance: f32,
    /// Coulomb friction against solid colliders.
    pub friction: f32,
    /// Equal integration intervals per animation step.
    pub substeps: u16,
    /// Constraint sweeps per substep.
    pub iterations: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            gravity: Vec3::NEG_Y * 9.81,
            wind: Vec3::ZERO,
            drag: 8.,
            damping: 2.,
            bend_compliance: 0.00008,
            root_compliance: 0.00002,
            friction: 0.3,
            substeps: 6,
            iterations: 8,
        }
    }
}

impl Settings {
    fn valid(self) -> bool {
        self.gravity.is_finite()
            && self.wind.is_finite()
            && self.substeps != 0
            && self.iterations != 0
            && [
                self.drag,
                self.damping,
                self.bend_compliance,
                self.root_compliance,
                self.friction,
            ]
            .iter()
            .all(|v| v.is_finite() && *v >= 0.)
    }
}

/// A set of simulated guide curves. Storage is reused across steps.
/// Clone a groom to checkpoint both the pose and velocities.
#[derive(Clone, Debug)]
pub struct Groom {
    pub settings: Settings,
    pub colliders: Vec<Collider>,
    /// Off by default. Enable with `Some(FiberContacts::default())`.
    pub contacts: Option<FiberContacts>,
    guides: Vec<Guide>,
    clumps: Vec<clump::Bundle>,
    scratch: contact::Workspace,
    stats: ContactStats,
}

impl Groom {
    /// Copy the rest curves, in the same order as [geometry::strands].
    pub fn new(paths: &[&[StrandPoint]]) -> Result<Self, HairError> {
        if paths.is_empty() {
            return Err(HairError::Guide);
        }
        let guides = paths
            .iter()
            .map(|path| Guide::new(path))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            settings: Settings::default(),
            colliders: Vec::new(),
            contacts: None,
            guides,
            clumps: Vec::new(),
            scratch: Default::default(),
            stats: ContactStats::default(),
        })
    }

    /// Restore the original guide coordinates and clear all motion. The
    /// current settings and collider list are preserved.
    pub fn reset(&mut self) {
        self.stats = ContactStats::default();
        for guide in &mut self.guides {
            guide.reset();
        }
    }

    /// Aggregate contact work for the last successful animation step.
    pub fn contact_stats(&self) -> ContactStats {
        self.stats
    }

    /// Current attachment poses in input order.
    pub fn roots(&self) -> impl ExactSizeIterator<Item = Root> + '_ {
        self.guides.iter().map(|guide| guide.root)
    }

    /// World-space curves for inspection or custom rendering.
    pub fn guides(&self) -> impl ExactSizeIterator<Item = &[StrandPoint]> {
        self.guides.iter().map(|guide| guide.points.as_slice())
    }

    /// Tessellate all animated guides, retaining guide indices as face labels.
    pub fn mesh(&self, options: StrandOptions) -> Result<Mesh, GeometryError> {
        geometry::strands(&self.guides().collect::<Vec<_>>(), options)
    }

    /// Advance with the current attachments held in place.
    pub fn step(&mut self, seconds: f32) -> Result<(), HairError> {
        self.advance(seconds, None)
    }

    /// Advance to a new pose. Positions interpolate linearly and rotations
    /// follow the shortest arc. Pass every guide's root in original order.
    /// Roots are kinematic and take precedence over collisions.
    pub fn step_to(&mut self, seconds: f32, roots: &[Root]) -> Result<(), HairError> {
        self.advance(seconds, Some(roots))
    }

    fn advance(&mut self, seconds: f32, roots: Option<&[Root]>) -> Result<(), HairError> {
        let settings = self.settings;
        let dt = seconds / f32::from(settings.substeps);
        if !settings.valid() || dt <= 0. || !(dt * dt).is_normal() {
            return Err(HairError::Settings);
        }
        if roots.is_some_and(|targets| {
            targets.len() != self.guides.len()
                || targets
                    .iter()
                    .any(|r| !r.position.is_finite() || !r.rotation.is_normalized())
        }) {
            return Err(HairError::Roots);
        }
        if self.colliders.iter().any(|c| !c.valid()) {
            return Err(HairError::Collider);
        }
        if self.contacts.is_some_and(|contacts| !contacts.valid()) {
            return Err(HairError::Contacts);
        }
        let solver = solver::Solver::new(settings, &self.colliders, dt);
        self.scratch.save(&self.guides, self.contacts.is_some());
        let result = solver.advance(
            &mut self.guides,
            roots,
            &mut self.clumps,
            self.contacts,
            &mut self.scratch,
        );
        if result.is_err() && self.contacts.is_some() {
            self.scratch.restore(&mut self.guides);
        }
        self.stats = result?;
        Ok(())
    }
}

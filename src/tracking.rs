//! Camera pose recovery, deterministic planar tracking and perspective overlays.
//!
//! [Pin] and [track] use normalized UVs. Planar tracking and corner pins
//! use pixel coordinates from the top left. The first pixel center
//! is (0.5, 0.5). Use [Frame::replace_rgba] to track decoded footage.
//! For a sequence, track consecutive **unmodified** plates and pass the
//! resulting corners to the next call, compositing onto a separate copy.
//! Refresh the reference periodically to limit accumulated drift.
//!
//! For a rigid 3D scene filmed with a moving camera, [Reconstructor]
//! recovers both camera poses and landmarks from pixel [FeatureTrack]s.
//! [RollingShutter] models the time of each sensor line on moving cameras.
//! For cloth or flexible labels, [SurfaceTracker] keeps a reference grid
//! attached to the same material points as they deform and reappear.

use crate::Frame;
use glam::{DMat3, Vec2};
use thiserror::Error;

mod composite;
mod features;
mod fit;
mod lens_map;
mod pose;
mod reconstruction;
mod surface;
#[cfg(test)]
mod tests;

pub use composite::corner_pin;
pub use features::FeatureDetector;
pub use lens_map::LensMap;
pub use pose::{Pin, Solution, solve, track};
pub use reconstruction::{
    Calibration, FeatureTrack, LensFit, Reconstruction, ReconstructionError, Reconstructor,
    RollingCamera, RollingError, RollingReconstruction, RollingShutter, RollingSolution,
    RollingSurface, ScanDirection,
};
pub use surface::{SurfaceError, SurfaceMatch, SurfaceMesh, SurfaceTrack, SurfaceTracker};

/// Boundary points corresponding to the overlay's TL, TR, BR, BL, in order.
pub type Quad = [Vec2; 4];

#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
pub enum TrackingError {
    #[error("expected a finite, strictly convex quadrilateral")]
    InvalidQuad,
    #[error("the point pairs do not determine an invertible projective transform")]
    Degenerate,
    #[error("insufficient consistent texture matches on the selected plane")]
    Lost,
    #[error("invalid tracking settings or opacity")]
    InvalidSettings,
}

/// A projective transform in double precision, acting on column vectors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Homography(DMat3);

impl Homography {
    pub const IDENTITY: Self = Self(DMat3::IDENTITY);

    /// Map the four boundary points exactly, including mirrored pins.
    pub fn between(from: Quad, to: Quad) -> Result<Self, TrackingError> {
        check(from)?;
        check(to)?;
        fit::solve(&std::array::from_fn::<_, 4, _>(|i| (from[i], to[i])))
            .ok_or(TrackingError::Degenerate)
    }

    /// None at the line at infinity or for non-finite coordinates.
    pub fn map(self, point: Vec2) -> Option<Vec2> {
        let p = self.0 * point.as_dvec2().extend(1.);
        let q = (p.truncate() / p.z).as_vec2();
        q.is_finite().then_some(q)
    }

    /// Reject quads straddling the projective horizon.
    pub fn map_quad(self, corners: Quad) -> Result<Quad, TrackingError> {
        check(corners)?;
        let mut out = corners;
        for p in &mut out {
            *p = self.map(*p).ok_or(TrackingError::Degenerate)?;
        }
        check(out)?;
        Ok(out)
    }

    pub fn matrix(self) -> DMat3 {
        self.0
    }
    pub fn inverse(self) -> Self {
        Self(self.0.inverse())
    }

    /// Apply this transform and then `next` (e.g. between successive frames).
    pub fn then(self, next: Self) -> Result<Self, TrackingError> {
        let h = next.0 * self.0;
        fit::checked(h).ok_or(TrackingError::Degenerate)
    }
}

fn check(quad: Quad) -> Result<(), TrackingError> {
    let mut signs = 0i32;
    for i in 0..4 {
        let a = quad[i].as_dvec2();
        let b = quad[(i + 1) % 4].as_dvec2();
        let c = quad[(i + 2) % 4].as_dvec2();
        let turn = (b - a).perp_dot(c - b);
        if !turn.is_finite() || turn.abs() <= 1e-10 * (b - a).length() * (c - b).length() {
            return Err(TrackingError::InvalidQuad);
        }
        signs += if turn > 0. { 1 } else { -1 };
    }
    if signs.abs() == 4 {
        Ok(())
    } else {
        Err(TrackingError::InvalidQuad)
    }
}

/// The estimated motion plus measurements for rejecting unreliable frames.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub motion: Homography,
    /// Correspondences retained after outlier rejection (reference, destination).
    pub inliers: Vec<(Vec2, Vec2)>,
    /// Root mean square forward reprojection error in destination pixels.
    pub rms: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct PlanarTracker {
    /// Maximum reference corners. The second plate gets twice this budget.
    pub max_features: usize,
    /// Minimum consensus count, at least four.
    pub min_inliers: usize,
    /// Symmetric transfer error tolerance, in pixels.
    pub tolerance: f32,
}

impl Default for PlanarTracker {
    fn default() -> Self {
        Self {
            max_features: 256,
            min_inliers: 8,
            tolerance: 2.5,
        }
    }
}

impl PlanarTracker {
    /// Estimate motion from decoded plates using normalized corner patches,
    /// mutual matching, RANSAC and subpixel refinement. Best for textured
    /// surfaces with modest changes in scale and rotation between exposures.
    pub fn track(
        self,
        reference: &Frame,
        target: &Frame,
        plane: Quad,
    ) -> Result<Track, TrackingError> {
        check(plane)?;
        self.validate()?;
        let track = features::estimate(self, reference, target, plane)?;
        track.motion.map_quad(plane)?;
        Ok(track)
    }

    /// Robustly fit externally supplied point matches, including outliers.
    pub fn estimate(self, pairs: &[(Vec2, Vec2)]) -> Result<Track, TrackingError> {
        self.validate()?;
        if pairs.iter().any(|(a, b)| !a.is_finite() || !b.is_finite()) {
            return Err(TrackingError::Degenerate);
        }
        fit::consensus(self, pairs)
    }

    fn validate(self) -> Result<(), TrackingError> {
        if self.min_inliers < 4
            || !(4..=4096).contains(&self.max_features)
            || !self.tolerance.is_finite()
            || self.tolerance <= 0.
        {
            return Err(TrackingError::InvalidSettings);
        }
        Ok(())
    }
}

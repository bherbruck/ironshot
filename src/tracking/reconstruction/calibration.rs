//! Shared centered intrinsics and first-order radial distortion. The camera
//! matrix stays pinhole so rendering and lens warping remain separate.

use super::{
    FeatureTrack, Input, Model, Reconstruction, ReconstructionError, Reconstructor, bundle,
};
use glam::{DVec2, Vec2};

/// Parameters to estimate jointly with poses and landmark positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LensFit {
    /// Keep the supplied field of view. Equivalent to [Reconstructor::solve].
    Fixed,
    /// Recover a single focal length from undistorted measurements.
    Focal,
    /// Fit a common focal length and the Brown radial coefficient k1.
    FocalAndRadial,
}

impl LensFit {
    pub(super) fn parameters(self) -> usize {
        match self {
            Self::Fixed => 0,
            Self::Focal => 1,
            Self::FocalAndRadial => 2,
        }
    }
}

/// Centered square-pixel lens shared by a rigid image sequence.
/// The standard errors are local, conditional on the accepted observations.
/// They do not include uncertainty in the scene model or control coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    pub size: [u32; 2],
    pub focal_px: f64,
    /// Distorted normalized radius is r * (1 + k1 * r^2).
    pub k1: f64,
    /// Approximate one-sigma error in pixels. None for fixed focal length.
    pub focal_sigma_px: Option<f64>,
    /// Approximate one-sigma error. None for fixed distortion.
    pub k1_sigma: Option<f64>,
}

impl Calibration {
    /// Undistorted vertical field of view in radians.
    pub fn fov_y(self) -> f32 {
        (2. * (self.size[1] as f64 * 0.5 / self.focal_px).atan()) as f32
    }

    /// Construct a centered lens from focal length in pixels and a
    /// dimensionless Brown radial coefficient. Pass zero for a pinhole.
    pub fn new(size: [u32; 2], focal_px: f64, k1: f64) -> Self {
        Self {
            size,
            focal_px,
            k1,
            focal_sigma_px: None,
            k1_sigma: None,
        }
    }

    /// Warp an ideal projected point into the source plate, in pixels.
    /// Returns None past the first fold of the radial mapping.
    pub fn distort(self, pixel: Vec2) -> Option<Vec2> {
        self.map(pixel, Intrinsics::distort)
    }

    /// Undo the plate's radial warp, in pixels, on the monotonic branch.
    pub fn undistort(self, pixel: Vec2) -> Option<Vec2> {
        self.map(pixel, Intrinsics::undistort)
    }

    fn map(self, pixel: Vec2, warp: fn(Intrinsics, DVec2) -> Option<DVec2>) -> Option<Vec2> {
        if !pixel.is_finite()
            || !(self.focal_px.is_finite() && self.focal_px > 0.)
            || !self.k1.is_finite()
            || self.size.contains(&0)
        {
            return None;
        }
        let center = DVec2::from_array(self.size.map(f64::from)) * 0.5;
        let lens = Intrinsics {
            gain: 1.,
            k1: self.k1,
        };
        let point = warp(lens, (pixel.as_dvec2() - center) / self.focal_px)?;
        let result = (point * self.focal_px + center).as_vec2();
        result.is_finite().then_some(result)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Intrinsics {
    /// Ratio of estimated focal length to the bootstrap focal length.
    pub gain: f64,
    pub k1: f64,
}

impl Intrinsics {
    pub const PINHOLE: Self = Self { gain: 1., k1: 0. };

    pub fn distort(self, p: DVec2) -> Option<DVec2> {
        let delta = self.k1 * p.length_squared();
        (1. + 3. * delta > 0.).then(|| p * (self.gain * (1. + delta)))
    }

    pub fn undistort(self, p: DVec2) -> Option<DVec2> {
        let q = p / self.gain;
        if self.k1 == 0. || q == DVec2::ZERO {
            return Some(q);
        }
        let target = q.length();
        let mut hi = if self.k1 < 0. {
            (-3. * self.k1).sqrt().recip()
        } else {
            target
        };
        let warp = |r: f64| r * (1. + self.k1 * r * r);
        if warp(hi) < target {
            return None;
        }
        let mut lo = 0.;
        let mut mid = target.min(hi);
        // Safeguard Newton's method on the physical branch near the fold.
        for _ in 0..48 {
            let error = warp(mid) - target;
            if error.abs() <= target * 1e-12 {
                return Some(q * (mid / target));
            }
            if error < 0. {
                lo = mid;
            } else {
                hi = mid;
            }
            mid -= error / (1. + 3. * self.k1 * mid * mid);
            if !(lo < mid && mid < hi) {
                mid = 0.5 * (lo + hi);
            }
        }
        Some(q * ((lo + hi) * 0.5 / target))
    }

    pub fn valid(self, data: &Input) -> bool {
        let focal = data.focal * self.gain;
        let fov = 2. * (data.center.y / focal).atan();
        (8f64.to_radians()..120f64.to_radians()).contains(&fov) && self.k1.abs() < 1.5
    }
}

impl Reconstructor {
    /// Recover a common lens from at least three translated and rotated views.
    /// The field of view passed to [Self::new] is an initial guess. Prefer
    /// [LensFit::Focal] for previously undistorted footage. Include corner
    /// features to constrain [LensFit::FocalAndRadial].
    ///
    /// The solver compares several initial lens hypotheses. It rejects
    /// weak lens information using the marginal covariance
    /// of the joint solution. Pure translation cannot generally determine
    /// focal length without metric scene constraints.
    pub fn calibrate(
        self,
        tracks: &[FeatureTrack],
        fit: LensFit,
    ) -> Result<Reconstruction, ReconstructionError> {
        if fit == LensFit::Fixed {
            return self.solve(tracks);
        }
        if tracks.first().is_none_or(|t| t.pixels.len() < 3)
            || !(8f32.to_radians()..120f32.to_radians()).contains(&self.fov_y)
        {
            return Err(ReconstructionError::Input);
        }
        let mut failure = ReconstructionError::Baseline;
        let mut best: Option<Reconstruction> = None;
        let mut best_cost = f64::INFINITY;
        let mut tried: Vec<(f32, f64)> = Vec::new();
        // Cover long, normal and wide lenses. A rectified bootstrap helps
        // when the pinhole epipolar error is already outside the pixel gate.
        for (degrees, k1) in [
            (self.fov_y.to_degrees(), 0.),
            (46., 0.),
            (72., 0.),
            (27., 0.),
            (96., 0.),
            (self.fov_y.to_degrees(), -0.15),
            (60., -0.15),
            (80., 0.15),
            (42., 0.15),
        ] {
            if k1 != 0. && fit != LensFit::FocalAndRadial {
                break;
            }
            if tried
                .iter()
                .any(|&(d, k)| (degrees - d).abs() < 0.1 && k == k1)
            {
                continue;
            }
            tried.push((degrees, k1));
            let lens = Self {
                fov_y: degrees.to_radians(),
                ..self
            };
            let mut data = Input::new(lens, tracks)?;
            data.fit = fit;
            let start = Intrinsics { gain: 1., k1 };
            // Only the initial two-view fit and camera registration use
            // rectified observations. Evaluate the bundle on the raw plate.
            let original = (k1 != 0.).then(|| data.obs.clone());
            if original.is_some() {
                for obs in data.obs.iter_mut().flatten() {
                    *obs = obs.and_then(|p| start.undistort(p));
                }
            }
            let mut model = match Model::bootstrap(&data) {
                Ok(model) => model,
                Err(error) => {
                    if failure == ReconstructionError::Baseline {
                        failure = error;
                    }
                    continue;
                }
            };
            model.intrinsics = start;
            if let Some(obs) = original {
                data.obs = obs;
            }
            match model.refine(&data) {
                Ok(candidate) => {
                    // Score on the full set. Each excluded observation costs
                    // the square of the pixel gate, avoiding a preference for
                    // a low RMS on a small subset of the image.
                    let cost = candidate.rms.powi(2) * candidate.accepted as f64
                        + (candidate.observations - candidate.accepted) as f64
                            * (self.tolerance as f64).powi(2);
                    let perfect =
                        candidate.accepted == candidate.observations && candidate.rms < 0.001;
                    // Independent starts agreeing on both the lens and the
                    // inliers provide an early exit on well-tracked footage.
                    let converged = candidate.accepted * 20 >= candidate.observations * 17
                        && candidate.rms < self.tolerance as f64 * 0.25
                        && best.as_ref().is_some_and(|old| {
                            (old.lens.focal_px / candidate.lens.focal_px - 1.).abs() < 1e-5
                                && (old.lens.k1 - candidate.lens.k1).abs() < 1e-5
                                && (old.rms - candidate.rms).abs() < 1e-6
                                && old.inliers == candidate.inliers
                        });
                    if cost < best_cost {
                        best_cost = cost;
                        best = Some(candidate);
                    }
                    if perfect || converged {
                        break;
                    }
                }
                Err(error) => failure = error,
            }
        }
        best.ok_or(failure)
    }
}

impl Model {
    pub(super) fn calibration(
        &self,
        data: &Input,
        inliers: &[Vec<bool>],
        error: f64,
    ) -> Result<Calibration, ReconstructionError> {
        let focal_px = data.focal * self.intrinsics.gain;
        let mut lens = Calibration::new(data.lens.size, focal_px, self.intrinsics.k1);
        if data.fit != LensFit::Fixed {
            let sigma = bundle::uncertainty(self, data, inliers, error)
                .ok_or(ReconstructionError::Calibration)?;
            if sigma[0] > 0.12 || sigma[1] > 0.25 {
                return Err(ReconstructionError::Calibration);
            }
            lens.focal_sigma_px = Some(focal_px * sigma[0]);
            if data.fit == LensFit::FocalAndRadial {
                lens.k1_sigma = Some(sigma[1]);
            }
        }
        Ok(lens)
    }
}

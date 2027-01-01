//! Shared intrinsics with radial and tangential distortion. The camera
//! matrix stays pinhole so rendering and lens warping remain separate.

use super::{
    FeatureTrack, Input, Model, Reconstruction, ReconstructionError, Reconstructor, bundle,
};
use glam::{DMat2, DVec2, Vec2};

/// Parameters to estimate jointly with poses and landmark positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LensFit {
    /// Keep the supplied field of view. Equivalent to [Reconstructor::solve].
    Fixed,
    /// Recover a single focal length from undistorted measurements.
    Focal,
    /// Fit a common focal length and the Brown radial coefficient k1.
    FocalAndRadial,
    /// Jointly estimate focal length, k1 and the two Brown decentering
    /// coefficients p1 and p2. The principal point remains centered.
    FocalRadialTangential,
}

impl LensFit {
    pub(super) fn parameters(self) -> usize {
        match self {
            Self::Fixed => 0,
            Self::Focal => 1,
            Self::FocalAndRadial => 2,
            Self::FocalRadialTangential => 4,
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
    /// First radial coefficient, with scale 1 + k1 * r^2.
    pub k1: f64,
    /// Vertical decentering term in normalized coordinates, Y down.
    pub p1: f64,
    /// Horizontal decentering term in normalized coordinates, X right.
    pub p2: f64,
    /// Approximate one-sigma error in pixels. None for fixed focal length.
    pub focal_sigma_px: Option<f64>,
    /// Approximate one-sigma error. None for fixed distortion.
    pub k1_sigma: Option<f64>,
    /// Marginal one-sigma errors for fitted tangential coefficients.
    pub p1_sigma: Option<f64>,
    pub p2_sigma: Option<f64>,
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
            p1: 0.,
            p2: 0.,
            focal_sigma_px: None,
            k1_sigma: None,
            p1_sigma: None,
            p2_sigma: None,
        }
    }

    /// Add known tangential distortion in the usual (p1, p2) order.
    /// For normalized coordinates (x, y), p1 contributes
    /// (2xy, x^2 + 3y^2) and p2 contributes (3x^2 + y^2, 2xy).
    #[must_use]
    pub fn with_tangential(self, p1: f64, p2: f64) -> Self {
        Self {
            p1,
            p2,
            p1_sigma: None,
            p2_sigma: None,
            ..self
        }
    }

    /// Warp an ideal projected point into the source plate, in pixels.
    /// Returns None for invalid coordinates or a locally folded mapping.
    pub fn distort(self, pixel: Vec2) -> Option<Vec2> {
        self.map(pixel, Intrinsics::distort)
    }

    /// Undo the plate's lens warp, in pixels, on the central branch.
    pub fn undistort(self, pixel: Vec2) -> Option<Vec2> {
        self.map(pixel, Intrinsics::undistort)
    }

    fn map(self, pixel: Vec2, warp: fn(Intrinsics, DVec2) -> Option<DVec2>) -> Option<Vec2> {
        if !pixel.is_finite()
            || !(self.focal_px.is_finite() && self.focal_px > 0.)
            || !self.k1.is_finite()
            || !self.p1.is_finite()
            || !self.p2.is_finite()
            || self.size.contains(&0)
        {
            return None;
        }
        let center = DVec2::from_array(self.size.map(f64::from)) * 0.5;
        let lens = Intrinsics {
            gain: 1.,
            k1: self.k1,
            p1: self.p1,
            p2: self.p2,
        };
        let point = warp(lens, (pixel.as_dvec2() - center) / self.focal_px)?;
        let result = (point * self.focal_px + center).as_vec2();
        result.is_finite().then_some(result)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Intrinsics {
    /// Ratio of estimated focal length to the bootstrap focal length.
    pub gain: f64,
    pub k1: f64,
    pub p1: f64,
    pub p2: f64,
}

fn positive(j: DMat2) -> bool {
    j.x_axis.x > 0. && j.determinant() > 1e-12 && j.is_finite()
}

// The Jacobian along a ray is quadratic. Its three Bernstein controls
// bound the curve by convexity. Subdivide only when the middle control
// might hide a fold between two positive definite endpoints.
fn unfolded(left: DMat2, control: DMat2, right: DMat2, depth: u8) -> bool {
    if positive(control) {
        return true;
    }
    let a = (left + control) * 0.5;
    let b = (right + control) * 0.5;
    let middle = (a + b) * 0.5;
    depth > 0
        && positive(middle)
        && unfolded(left, a, middle, depth - 1)
        && unfolded(middle, b, right, depth - 1)
}

impl Intrinsics {
    pub const PINHOLE: Self = Self {
        gain: 1.,
        k1: 0.,
        p1: 0.,
        p2: 0.,
    };

    // The Brown offset is a * r² + 2(a · p)p. Its derivative is symmetric.
    // Both bundle adjustment and inverse warping use this exact derivative.
    pub(super) fn evaluate(self, p: DVec2) -> Option<(DVec2, DMat2)> {
        let a = DVec2::new(self.p2, self.p1);
        let scale = 1. + self.k1 * p.length_squared() + 2. * a.dot(p);
        let mixed = 2. * (self.k1 * p.x * p.y + a.x * p.y + a.y * p.x);
        let diagonal = p * (2. * self.k1 * p + 4. * a) + DVec2::splat(scale);
        let j = DMat2::from_cols(DVec2::new(diagonal.x, mixed), DVec2::new(mixed, diagonal.y));
        // The central branch has a positive definite Jacobian. Reject
        // orientation reversals and nearly singular Newton steps.
        if !positive(j) {
            return None;
        }
        // A positive radial term can turn a folded map positive again
        // far from the center. With k1 > 3|a|² the Jacobian is globally
        // positive by completing the square. Otherwise check the segment
        // where a directional quadratic could have two roots before p.
        if self.k1 > 0.
            && self.k1 <= 3. * a.length_squared()
            && 3. * self.k1 * p.length_squared() >= 1.
        {
            let cross = a.x * p.y + a.y * p.x;
            let diag = DVec2::splat(1. + a.dot(p)) + 2. * a * p;
            let control = DMat2::from_cols(DVec2::new(diag.x, cross), DVec2::new(cross, diag.y));
            if !unfolded(DMat2::IDENTITY, control, j, 12) {
                return None;
            }
        }
        let warped = p * scale + a * p.length_squared();
        Some((warped * self.gain, j * self.gain))
    }

    /// Projection, derivative with respect to ideal coordinates and columns
    /// for log focal length, k1, p1 and p2, in bundle parameter order.
    pub(super) fn derivatives(self, p: DVec2) -> Option<(DVec2, DMat2, [DVec2; 4])> {
        let (prediction, jacobian) = self.evaluate(p)?;
        let r2 = p.length_squared();
        let columns = [
            prediction,
            p * (self.gain * r2),
            (DVec2::Y * r2 + 2. * p.y * p) * self.gain,
            (DVec2::X * r2 + 2. * p.x * p) * self.gain,
        ];
        Some((prediction, jacobian, columns))
    }

    pub fn distort(self, p: DVec2) -> Option<DVec2> {
        if self.p1 != 0. || self.p2 != 0. {
            return self.evaluate(p).map(|(q, _)| q);
        }
        let delta = self.k1 * p.length_squared();
        (1. + 3. * delta > 0.).then(|| p * (self.gain * (1. + delta)))
    }

    pub fn undistort(self, p: DVec2) -> Option<DVec2> {
        if self.p1 != 0. || self.p2 != 0. {
            return self.inverse_2d(p);
        }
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

    fn inverse_2d(self, target: DVec2) -> Option<DVec2> {
        // Start at the optical center so even an expanded source coordinate
        // outside the invertible domain can have a valid preimage.
        let mut p = DVec2::ZERO;
        let mut state = self.evaluate(p)?;
        let threshold = 1e-24 * (1. + target.length_squared());
        for _ in 0..24 {
            let residual = state.0 - target;
            let cost = residual.length_squared();
            if cost < threshold {
                return Some(p);
            }
            let mut step = state.1.inverse() * residual;
            let (next, value) = (0..12).find_map(|_| {
                let candidate = p - step;
                step *= 0.5;
                self.evaluate(candidate)
                    .filter(|(q, _)| q.distance_squared(target) < cost)
                    .map(|v| (candidate, v))
            })?;
            p = next;
            state = value;
        }
        None
    }

    pub fn valid(self, data: &Input) -> bool {
        let focal = data.focal * self.gain;
        let fov = 2. * (data.center.y / focal).atan();
        (8f64.to_radians()..120f64.to_radians()).contains(&fov)
            && self.k1.abs() < 1.5
            && self.p1.abs() < 0.15
            && self.p2.abs() < 0.15
    }
}

impl Reconstructor {
    /// Recover a common lens from at least three translated and rotated views.
    /// The field of view passed to [Self::new] is an initial guess. Prefer
    /// [LensFit::Focal] for previously undistorted footage. Include corner
    /// features to constrain [LensFit::FocalAndRadial] or
    /// [LensFit::FocalRadialTangential].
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
            if k1 != 0. && fit == LensFit::Focal {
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
            let start = Intrinsics {
                k1,
                ..Intrinsics::PINHOLE
            };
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
                                && (old.lens.p1 - candidate.lens.p1).abs() < 1e-5
                                && (old.lens.p2 - candidate.lens.p2).abs() < 1e-5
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
        let mut lens = Calibration::new(data.lens.size, focal_px, self.intrinsics.k1)
            .with_tangential(self.intrinsics.p1, self.intrinsics.p2);
        if data.fit != LensFit::Fixed {
            let sigma = bundle::uncertainty(self, data, inliers, error)
                .ok_or(ReconstructionError::Calibration)?;
            if sigma[0] > 0.12 || sigma[1] > 0.25 || sigma[2] > 0.025 || sigma[3] > 0.025 {
                return Err(ReconstructionError::Calibration);
            }
            lens.focal_sigma_px = Some(focal_px * sigma[0]);
            if data.fit.parameters() >= 2 {
                lens.k1_sigma = Some(sigma[1]);
            }
            if data.fit == LensFit::FocalRadialTangential {
                lens.p1_sigma = Some(sigma[2]);
                lens.p2_sigma = Some(sigma[3]);
            }
        }
        Ok(lens)
    }
}

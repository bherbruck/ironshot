//! Structure from motion for rigid objects and camera moves.
//!
//! Supply matched landmarks in top-left pixel coordinates. The solver
//! recovers a two-view baseline, adds views by resection and jointly
//! optimizes the poses and unknown landmarks. No initial poses are needed.

pub(super) mod algebra;
mod bundle;
mod calibration;
mod rolling;
mod seed;
#[cfg(test)]
mod tests;
mod views;

use crate::{Camera, Projection};
use calibration::Intrinsics;
pub use calibration::{Calibration, LensFit};
use glam::{DQuat, DVec2, DVec3, Vec2, Vec3};
pub use rolling::{
    RollingCamera, RollingError, RollingReconstruction, RollingShutter, RollingSolution,
    RollingSurface, ScanDirection,
};
use thiserror::Error;

/// Observations of a single static landmark in camera order. Use None for
/// occlusion. Surveyed anchors are fixed in the final bundle adjustment.
#[derive(Clone, Debug)]
pub struct FeatureTrack {
    pub pixels: Vec<Option<Vec2>>,
    pub anchor: Option<Vec3>,
}

/// A centered pinhole lens with square pixels, constant across the shot.
/// For a fixed lens, correct distortion before calling [Self::solve].
/// Use [Self::calibrate] to estimate the focal length and optional distortion.
#[derive(Clone, Copy, Debug)]
pub struct Reconstructor {
    pub size: [u32; 2],
    /// Vertical field of view in radians.
    pub fov_y: f32,
    /// Inlier radius in pixels.
    pub tolerance: f32,
    /// Minimum triangulation angle in radians.
    pub min_parallax: f32,
    /// Maximum eight-point hypotheses per seed pair.
    pub trials: usize,
    /// Maximum nonlinear iterations in each bundle adjustment.
    pub iterations: usize,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ReconstructionError {
    #[error(
        "expected valid lens settings and uniform tracks for 2..=96 views (at least 3 for self-calibration)"
    )]
    Input,
    #[error("need ten shared, nonplanar landmarks with measurable parallax")]
    Baseline,
    #[error("view {0} lacks a consistent pose supported by six triangulated tracks")]
    View(usize),
    #[error("survey alignment needs at least three consistent noncollinear control points")]
    Anchors,
    #[error("the reconstruction became numerically singular")]
    Singular,
    #[error("the views do not constrain a common lens reliably")]
    Calibration,
}

/// Cameras and landmarks are in input order. Without anchors, the first
/// seed camera is at the origin facing -Z, Y up, with a unit seed baseline.
#[derive(Clone, Debug)]
pub struct Reconstruction {
    /// Shared image geometry. Cameras use its undistorted projection.
    pub lens: Calibration,
    pub cameras: Vec<Camera>,
    /// None for tracks without a reliable triangulation.
    pub points: Vec<Option<Vec3>>,
    /// Per-track, per-view acceptance mask. Missing observations are false.
    pub inliers: Vec<Vec<bool>>,
    pub seed_views: [usize; 2],
    pub observations: usize,
    pub accepted: usize,
    /// RMS pixel reprojection error on the accepted observations.
    pub rms: f64,
    /// RMS before joint refinement on accepted observations that had an
    /// initial projection.
    pub initial_rms: f64,
    /// Accepted Levenberg-Marquardt updates across all bundle passes.
    pub updates: usize,
}

/// World to camera. Computer vision convention (+X right, +Y down, +Z
/// forward) internally. Conversion to Ironshot is at the API boundary.
#[derive(Clone, Copy, Debug)]
struct Pose {
    rotation: DQuat,
    offset: DVec3,
}

impl Pose {
    const IDENTITY: Self = Self {
        rotation: DQuat::IDENTITY,
        offset: DVec3::ZERO,
    };
    fn center(self) -> DVec3 {
        self.rotation.conjugate() * (-self.offset)
    }
    fn local(self, p: DVec3) -> DVec3 {
        self.rotation * p + self.offset
    }
    fn project(self, p: DVec3) -> Option<DVec2> {
        let q = self.local(p);
        (q.z > 1e-10 && q.is_finite()).then(|| q.truncate() / q.z)
    }
    fn ray(self, xy: DVec2) -> DVec3 {
        self.rotation.conjugate() * xy.extend(1.).normalize()
    }
    fn camera(self, fov_y: f32) -> Camera {
        let inv = self.rotation.conjugate();
        let eye = self.center().as_vec3();
        let distance = eye.abs().max_element().max(1.);
        Camera {
            eye,
            target: eye + (inv * DVec3::Z).as_vec3() * distance,
            up: (inv * DVec3::NEG_Y).as_vec3(),
            projection: Projection::Perspective { fov_y },
            ..Default::default()
        }
    }
}

#[derive(Clone)]
struct Model {
    intrinsics: Intrinsics,
    poses: Vec<Option<Pose>>,
    points: Vec<Option<DVec3>>,
    seed: [usize; 2],
}

struct Input {
    fit: LensFit,
    lens: Reconstructor,
    views: usize,
    focal: f64,
    center: DVec2,
    tolerance: f64,
    min_sine: f64,
    obs: Vec<Vec<Option<DVec2>>>,
    anchors: Vec<Option<DVec3>>,
}

impl Reconstructor {
    pub fn new(size: [u32; 2], fov_y: f32) -> Self {
        Self {
            size,
            fov_y,
            tolerance: 2.5,
            min_parallax: 0.75f32.to_radians(),
            trials: 640,
            iterations: 30,
        }
    }

    /// Use at least ten tracks shared by a translated camera pair. Include
    /// features at different depths. Supply no anchors for a relative solve
    /// or three or more non-collinear surveyed tracks for CAD coordinates.
    pub fn solve(self, tracks: &[FeatureTrack]) -> Result<Reconstruction, ReconstructionError> {
        let data = Input::new(self, tracks)?;
        Model::bootstrap(&data)?.refine(&data)
    }
}

impl Model {
    fn bootstrap(data: &Input) -> Result<Model, ReconstructionError> {
        let (seed, pose) = seed::find(data).ok_or(ReconstructionError::Baseline)?;
        let mut model = Model {
            intrinsics: Intrinsics::PINHOLE,
            poses: vec![None; data.views],
            points: vec![None; data.obs.len()],
            seed,
        };
        model.poses[seed[0]] = Some(Pose::IDENTITY);
        model.poses[seed[1]] = Some(pose);
        model.triangulate(data);
        if model.points.iter().flatten().count() < 10 {
            return Err(ReconstructionError::Baseline);
        }
        model.register(data)?;
        Ok(model)
    }

    fn refine(mut self, data: &Input) -> Result<Reconstruction, ReconstructionError> {
        let initial = self.clone();
        let mut updates = bundle::optimize(data, &mut self, false)?;
        let anchored = data.anchors.iter().any(Option::is_some);
        if anchored {
            self.align(data)?;
            updates += bundle::optimize(data, &mut self, true)?;
        } else {
            self.y_up();
        }
        self.finish(data, &initial, updates)
    }

    fn project(&self, i: usize, x: DVec3) -> Option<DVec2> {
        self.intrinsics.distort(self.poses[i]?.project(x)?)
    }
}

impl Input {
    fn new(lens: Reconstructor, tracks: &[FeatureTrack]) -> Result<Self, ReconstructionError> {
        let views = tracks.first().map_or(0, |t| t.pixels.len());
        if lens.size.contains(&0)
            || !(2..=96).contains(&views)
            || !(0.001..std::f32::consts::PI - 0.001).contains(&lens.fov_y)
            || !lens.tolerance.is_finite()
            || lens.tolerance <= 0.
            || !(1e-5..std::f32::consts::FRAC_PI_2).contains(&lens.min_parallax)
            || !(1..=100_000).contains(&lens.trials)
            || !(1..=200).contains(&lens.iterations)
            || tracks.iter().any(|t| {
                t.pixels.len() != views
                    || t.pixels.iter().flatten().any(|p| !p.is_finite())
                    || t.anchor.is_some_and(|p| !p.is_finite())
            })
        {
            return Err(ReconstructionError::Input);
        }
        let center = DVec2::new(lens.size[0] as f64, lens.size[1] as f64) * 0.5;
        let focal = center.y / (0.5 * lens.fov_y as f64).tan();
        let obs = tracks
            .iter()
            .map(|t| {
                t.pixels
                    .iter()
                    .map(|p| p.map(|p| (p.as_dvec2() - center) / focal))
                    .collect()
            })
            .collect();
        let anchors = tracks
            .iter()
            .map(|t| t.anchor.map(|p| p.as_dvec3()))
            .collect();
        Ok(Self {
            fit: LensFit::Fixed,
            lens,
            views,
            focal,
            center,
            tolerance: lens.tolerance as f64 / focal,
            min_sine: (lens.min_parallax as f64).sin(),
            obs,
            anchors,
        })
    }
}

impl Model {
    fn finish(
        &self,
        data: &Input,
        initial: &Model,
        updates: usize,
    ) -> Result<Reconstruction, ReconstructionError> {
        let mut points = vec![None; self.points.len()];
        let mut inliers = vec![vec![false; data.views]; points.len()];
        let mut support = vec![0; data.views];
        let mut error = 0.;
        let mut before = 0.;
        let mut before_count = 0;
        let mut accepted = 0;
        let mut controls = Vec::new();
        for (k, &point) in self.points.iter().enumerate() {
            let Some(point) = point else { continue };
            let mut matched = Vec::new();
            for (i, obs) in data.obs[k].iter().enumerate() {
                let Some(pixel) = *obs else { continue };
                let Some(uv) = self.project(i, point) else {
                    continue;
                };
                let e = uv.distance_squared(pixel);
                if e <= data.tolerance.powi(2)
                    && let Some(ray) = self.intrinsics.undistort(pixel)
                {
                    matched.push((i, pixel, ray, e));
                }
            }
            if matched.len() < 2 {
                continue;
            }
            let mut angle = 0f64;
            for &(i, _, p, _) in &matched {
                let u = self.poses[i].unwrap().ray(p);
                for &(j, _, q, _) in &matched {
                    angle = angle.max(u.cross(self.poses[j].unwrap().ray(q)).length());
                }
            }
            if angle < data.min_sine {
                continue;
            }
            if let Some(control) = data.anchors[k] {
                controls.push(control);
            }
            let result = point.as_vec3();
            if !result.is_finite() {
                return Err(ReconstructionError::Singular);
            }
            points[k] = Some(result);
            for (i, pixel, _, e) in matched {
                inliers[k][i] = true;
                support[i] += 1;
                accepted += 1;
                error += e;
                if let Some(q) = initial.points[k].and_then(|x| initial.project(i, x)) {
                    before += q.distance_squared(pixel);
                    before_count += 1;
                }
            }
        }
        if data.anchors.iter().any(Option::is_some) && !views::spans_plane(&controls) {
            return Err(ReconstructionError::Anchors);
        }
        if let Some(view) = support.iter().position(|&n| n < 6) {
            return Err(ReconstructionError::View(view));
        }
        if before_count == 0 {
            return Err(ReconstructionError::Singular);
        }
        let lens = self.calibration(data, &inliers, error)?;
        let cameras = self
            .poses
            .iter()
            .map(|p| {
                let mut camera = p.ok_or(ReconstructionError::Singular)?.camera(lens.fov_y());
                let mut min = f32::INFINITY;
                let mut max = 0f32;
                for &point in points.iter().flatten() {
                    let depth = camera.forward().dot(point - camera.eye);
                    if depth > 0. {
                        min = min.min(depth);
                        max = max.max(depth);
                    }
                }
                camera.near = min * 0.1;
                camera.far = max * 10.;
                camera
                    .is_valid()
                    .then_some(camera)
                    .ok_or(ReconstructionError::Singular)
            })
            .collect::<Result<_, _>>()?;
        Ok(Reconstruction {
            lens,
            cameras,
            points,
            inliers,
            seed_views: self.seed,
            accepted,
            observations: data.obs.iter().map(|o| o.iter().flatten().count()).sum(),
            rms: data.focal * (error / accepted as f64).sqrt(),
            initial_rms: data.focal * (before / before_count as f64).sqrt(),
            updates,
        })
    }
}

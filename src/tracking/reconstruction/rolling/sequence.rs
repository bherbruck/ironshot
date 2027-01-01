//! Correct matched positions with the row pose and recovered depth, then
//! rerun bundle adjustment on midpoint observations. Each pass starts from
//! the original sensor measurements, avoiding cumulative resampling drift.

use super::super::{FeatureTrack, Reconstruction, Reconstructor};
use super::{RollingCamera, RollingError, RollingShutter};
use crate::Camera;
use glam::Vec3;

/// Sparse structure from a uniformly sampled sequence. Diagnostics are
/// measured against the **original** plate coordinates at their scan times.
#[derive(Clone, Debug)]
pub struct RollingReconstruction {
    pub cameras: Vec<RollingCamera>,
    pub points: Vec<Option<Vec3>>,
    pub seed_views: [usize; 2],
    pub inliers: Vec<Vec<bool>>,
    pub accepted: usize,
    pub observations: usize,
    pub rms: f64,
    /// Number of midpoint correction passes in the selected model.
    pub passes: usize,
}

impl RollingShutter {
    /// Recover a rigid scene and line-aware camera path from matched raw
    /// pixels. The first pass needs enough matches for a pinhole bootstrap.
    /// Rates are finite differences of the midpoint path. Known 3D anchors
    /// may establish scale and orientation as in [Reconstructor::solve].
    pub fn reconstruct(
        self,
        tracks: &[FeatureTrack],
        fps: f64,
    ) -> Result<RollingReconstruction, RollingError> {
        self.camera(Camera::default(), Vec3::ZERO, Vec3::ZERO)?;
        let views = tracks.first().map_or(0, |t| t.pixels.len());
        if !fps.is_finite()
            || fps <= 0.
            || !(2..=96).contains(&views)
            || tracks.iter().any(|t| {
                t.pixels.len() != views
                    || t.pixels.iter().flatten().any(|p| !p.is_finite())
                    || t.anchor.is_some_and(|x| !x.is_finite())
            })
        {
            return Err(RollingError::Input);
        }
        let mut corrected = tracks.to_vec();
        for t in &mut corrected {
            for p in &mut t.pixels {
                *p = p.and_then(|p| self.lens.undistort(p));
            }
        }
        let mut solver = Reconstructor::new(self.lens.size, self.lens.fov_y());
        let mut current = solver.solve(&corrected);
        // Moderate initial skew may put good tracks outside the final gate.
        for tolerance in [5., 10., 20.] {
            if current.is_ok() {
                break;
            }
            solver.tolerance = tolerance;
            current = solver.solve(&corrected);
        }
        let mut current = current.map_err(RollingError::Sequence)?;
        let mut best = None;
        let mut loss = f64::INFINITY;
        for pass in 0..=5 {
            let cameras = self.trajectory(&current.cameras, fps)?;
            let result = RollingReconstruction::measure(cameras, &current, tracks, pass);
            let penalty = result.rms.powi(2) * result.accepted as f64
                + (result.observations - result.accepted) as f64 * 2.5f64.powi(2);
            let supported = (0..views).all(|i| result.inliers.iter().filter(|t| t[i]).count() >= 6);
            let stable =
                supported && best.is_some() && (loss - penalty).abs() < 1e-6 * loss.max(1.);
            if pass < 5 && self.readout_seconds > 0. && !stable {
                result.compensate(tracks, &current.points, &mut corrected);
            }
            if supported && penalty < loss {
                loss = penalty;
                best = Some(result);
            }
            if pass == 5 || self.readout_seconds == 0. || stable {
                break;
            }
            solver.tolerance = (solver.tolerance * 0.5).max(2.5);
            match solver.solve(&corrected) {
                Ok(model) => current = model,
                Err(_) if best.is_some() => break,
                Err(error) => return Err(RollingError::Sequence(error)),
            }
        }
        best.ok_or(RollingError::Support)
    }
}

impl RollingReconstruction {
    fn measure(
        cameras: Vec<RollingCamera>,
        model: &Reconstruction,
        tracks: &[FeatureTrack],
        passes: usize,
    ) -> Self {
        let mut inliers = vec![vec![false; cameras.len()]; tracks.len()];
        let mut accepted = 0;
        let mut observations = 0;
        let mut error = 0.;
        let mut points = model.points.clone();
        for (k, track) in tracks.iter().enumerate() {
            let mut hits = 0;
            let mut loss = 0.;
            for (i, pixel) in track.pixels.iter().enumerate() {
                let Some(pixel) = pixel else { continue };
                observations += 1;
                if let Some(p) = model.points[k].and_then(|x| cameras[i].project(x)) {
                    let d = p.distance_squared(*pixel);
                    if d <= 2.5 * 2.5 {
                        inliers[k][i] = true;
                        hits += 1;
                        loss += d as f64;
                    }
                }
            }
            if hits < 2 {
                inliers[k].fill(false);
                points[k] = None;
            } else {
                accepted += hits;
                error += loss;
            }
        }
        Self {
            cameras,
            points,
            seed_views: model.seed_views,
            inliers,
            accepted,
            observations,
            rms: (error / accepted.max(1) as f64).sqrt(),
            passes,
        }
    }

    fn compensate(
        &self,
        original: &[FeatureTrack],
        provisional: &[Option<Vec3>],
        corrected: &mut [FeatureTrack],
    ) {
        for (k, (raw, out)) in original.iter().zip(corrected).enumerate() {
            // The preliminary solve may have reliable depth before its
            // motion model agrees with the final pixel gate.
            let point = raw.anchor.or(provisional[k]);
            for (i, (&pixel, output)) in raw.pixels.iter().zip(&mut out.pixels).enumerate() {
                let Some(p) = pixel else { continue };
                let camera = &self.cameras[i];
                let depth = point.and_then(|world| {
                    let sample = camera.model.at(camera.sensor_time(p)?);
                    let z = (sample.rotation.conjugate() * (world.as_dvec3() - sample.eye)).z;
                    (z > 0.).then_some(z as f32)
                });
                *output = camera.rectify(p, depth);
            }
        }
    }
}

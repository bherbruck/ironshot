//! Rolling-shutter match moves. Time comes from the physical sensor
//! coordinate after lens distortion. Midpoint cameras are ordinary pinholes.

mod fit;
mod sequence;
#[cfg(test)]
mod tests;
mod warp;

pub use fit::RollingSolution;
pub use sequence::RollingReconstruction;
pub use warp::RollingSurface;

use super::{Calibration, Intrinsics};
use crate::{Camera, Projection};
use glam::{DMat2, DMat3, DQuat, DVec2, DVec3, Vec2, Vec3};
use thiserror::Error;

/// Sensor scan order in the orientation of the decoded plate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScanDirection {
    #[default]
    TopToBottom,
    BottomToTop,
    LeftToRight,
    RightToLeft,
}

/// Intrinsics and sensor timing shared by a clip. The shutter traverses the
/// active image in `readout_seconds`, independent of the frame interval.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RollingShutter {
    pub lens: Calibration,
    pub readout_seconds: f64,
    pub direction: ScanDirection,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum RollingError {
    #[error("expected valid lens, readout, scan dimensions and perspective pose")]
    Input,
    #[error("camera motion must be finite and rotate less than half a turn during readout")]
    Motion,
    #[error("not enough consistent 3D pins or insufficient coverage along the scan")]
    Support,
    #[error("pose and velocity cannot be separated from these observations")]
    Degenerate,
    #[error("expected a valid plane or one axial depth per output pixel")]
    Surface,
    #[error("could not initialize the camera sequence")]
    Sequence(#[source] super::ReconstructionError),
}

/// Constant world-space linear and angular velocities during one readout.
/// Use [RollingShutter::camera] for a known motion or
/// [RollingShutter::trajectory] to estimate motion from adjacent poses.
#[derive(Clone, Copy, Debug)]
pub struct RollingCamera {
    shutter: RollingShutter,
    camera: Camera,
    model: Model,
    size: DVec2,
    scan: DVec2,
    lens: Intrinsics,
}

// Camera to world. Local +X right, +Y down, +Z forward. Translational and
// angular increments are over the full readout so their scale is independent
// of seconds, including high-speed footage.
#[derive(Clone, Copy, Debug)]
struct Model {
    eye: DVec3,
    rotation: DQuat,
    travel: DVec3,
    spin: DVec3,
}

#[derive(Clone, Copy)]
struct Sample {
    eye: DVec3,
    rotation: DQuat,
    turn: DQuat,
}

struct ProjectionSample {
    pixel: DVec2,
    local: DVec3,
    derivative: DMat2,
}

impl ProjectionSample {
    /// Multiplication by the 2x3 perspective and lens Jacobian.
    fn push(&self, v: DVec3) -> DVec2 {
        let normalized = self.local.truncate() / self.local.z;
        self.derivative * ((v.truncate() - normalized * v.z) / self.local.z)
    }
}

fn attitude(camera: Camera) -> Result<DQuat, RollingError> {
    if !camera.is_valid() || camera.is_orthographic() {
        return Err(RollingError::Input);
    }
    let z = camera.forward().as_dvec3().normalize();
    let x = z.cross(camera.up.as_dvec3()).normalize();
    let q = DQuat::from_mat3(&DMat3::from_cols(x, z.cross(x), z)).normalize();
    q.is_finite().then_some(q).ok_or(RollingError::Input)
}

impl RollingShutter {
    /// A readout of zero is a global shutter. Specify the direction in
    /// displayed image coordinates, accounting for any rotation on decode.
    pub fn new(lens: Calibration, readout_seconds: f64) -> Self {
        Self {
            lens,
            readout_seconds,
            direction: ScanDirection::TopToBottom,
        }
    }

    /// Bind a pose at the temporal midpoint. The calibration supplies the
    /// FOV. Rates are world units per second and right-handed radians per
    /// second about world axes, respectively.
    pub fn camera(
        self,
        mut midpoint: Camera,
        velocity: Vec3,
        angular_velocity: Vec3,
    ) -> Result<RollingCamera, RollingError> {
        let lens = self.lens;
        if lens.size.iter().any(|v| !(1..=8192).contains(v))
            || !self.readout_seconds.is_finite()
            || self.readout_seconds < 0.
            || ![lens.focal_px, lens.k1, lens.p1, lens.p2]
                .iter()
                .all(|v| v.is_finite())
            || lens.focal_px <= 0.
            || midpoint.is_orthographic()
        {
            return Err(RollingError::Input);
        }
        midpoint.projection = Projection::Perspective {
            fov_y: lens.fov_y(),
        };
        let rotation = attitude(midpoint)?;
        let size = DVec2::from_array(lens.size.map(f64::from));
        let scan = match self.direction {
            ScanDirection::TopToBottom => DVec2::Y,
            ScanDirection::BottomToTop => DVec2::NEG_Y,
            ScanDirection::LeftToRight => DVec2::X,
            ScanDirection::RightToLeft => DVec2::NEG_X,
        } / size;
        let model = Model {
            eye: midpoint.eye.as_dvec3(),
            rotation,
            travel: velocity.as_dvec3() * self.readout_seconds,
            spin: angular_velocity.as_dvec3() * self.readout_seconds,
        };
        if !model.valid() {
            return Err(RollingError::Motion);
        }
        Ok(RollingCamera {
            shutter: self,
            camera: midpoint,
            model,
            size,
            scan,
            lens: Intrinsics {
                gain: lens.focal_px,
                k1: lens.k1,
                p1: lens.p1,
                p2: lens.p2,
            },
        })
    }

    /// Differentiate uniformly sampled midpoint poses. Use the actual cadence
    /// of the supplied poses, including any keyframe subsampling. Endpoints
    /// use one-sided rates. Split clips at cuts before calling this method.
    pub fn trajectory(
        self,
        poses: &[Camera],
        fps: f64,
    ) -> Result<Vec<RollingCamera>, RollingError> {
        if poses.len() < 2 || !fps.is_finite() || fps <= 0. {
            return Err(RollingError::Input);
        }
        let orientations = poses
            .iter()
            .copied()
            .map(attitude)
            .collect::<Result<Vec<_>, _>>()?;
        let mut rates = Vec::with_capacity(poses.len() - 1);
        for (i, pair) in poses.windows(2).enumerate() {
            let velocity = (pair[1].eye.as_dvec3() - pair[0].eye.as_dvec3()) * fps;
            let mut relative = (orientations[i + 1] * orientations[i].conjugate()).normalize();
            if relative.w < 0. {
                relative = -relative;
            }
            rates.push((velocity, relative.to_scaled_axis() * fps));
        }
        poses
            .iter()
            .enumerate()
            .map(|(i, &pose)| {
                let before = rates[i.saturating_sub(1)];
                let after = rates[i.min(rates.len() - 1)];
                self.camera(
                    pose,
                    ((before.0 + after.0) * 0.5).as_vec3(),
                    ((before.1 + after.1) * 0.5).as_vec3(),
                )
            })
            .collect()
    }
}

impl Model {
    fn valid(&self) -> bool {
        self.eye.is_finite()
            && self.rotation.is_finite()
            && self.travel.is_finite()
            && self.spin.length() < std::f64::consts::PI
    }

    fn at(self, t: f64) -> Sample {
        let turn = DQuat::from_scaled_axis(self.spin * t);
        Sample {
            eye: self.eye + self.travel * t,
            rotation: turn * self.rotation,
            turn,
        }
    }
}

impl RollingCamera {
    pub fn shutter(&self) -> RollingShutter {
        self.shutter
    }

    /// Camera at mid-readout, with the undistorted lens projection.
    pub fn midpoint(&self) -> Camera {
        self.as_camera(self.model.at(0.))
    }

    /// Return linear and angular velocity in world units/s and radians/s.
    /// Both are zero for a global shutter.
    pub fn rates(&self) -> (Vec3, Vec3) {
        let s = self.shutter.readout_seconds;
        if s == 0. {
            return (Vec3::ZERO, Vec3::ZERO);
        }
        (
            (self.model.travel / s).as_vec3(),
            (self.model.spin / s).as_vec3(),
        )
    }

    fn as_camera(&self, sample: Sample) -> Camera {
        let eye = sample.eye.as_vec3();
        let focus = self.camera.eye.distance(self.camera.target);
        Camera {
            eye,
            target: eye + (sample.rotation * DVec3::Z).as_vec3() * focus,
            up: (sample.rotation * DVec3::NEG_Y).as_vec3(),
            ..self.camera
        }
    }

    fn time(&self, p: DVec2) -> f64 {
        (p - self.size * 0.5).dot(self.scan)
    }

    fn sensor_time(&self, p: Vec2) -> Option<f64> {
        let p = p.as_dvec2();
        (p.cmpge(DVec2::ZERO).all() && p.cmple(self.size).all()).then(|| self.time(p))
    }

    /// Time in seconds relative to the midpoint. Pixel centers start at 0.5.
    pub fn time_offset(&self, pixel: Vec2) -> Option<f64> {
        Some(self.sensor_time(pixel)? * self.shutter.readout_seconds)
    }

    /// Instantaneous perspective pose at the raw sensor position.
    pub fn at_pixel(&self, pixel: Vec2) -> Option<Camera> {
        Some(self.as_camera(self.model.at(self.sensor_time(pixel)?)))
    }

    /// World origin and unit ray through a distorted source pixel.
    pub fn ray(&self, pixel: Vec2) -> Option<(Vec3, Vec3)> {
        let sample = self.model.at(self.sensor_time(pixel)?);
        let xy = self.lens.undistort(pixel.as_dvec2() - self.size * 0.5)?;
        let ray = sample.rotation * xy.extend(1.).normalize();
        Some((sample.eye.as_vec3(), ray.as_vec3()))
    }

    fn observed(&self, local: DVec3) -> Option<ProjectionSample> {
        if local.z <= 1e-10 || !local.is_finite() {
            return None;
        }
        let (offset, derivative) = self.lens.evaluate(local.truncate() / local.z)?;
        Some(ProjectionSample {
            pixel: offset + self.size * 0.5,
            local,
            derivative,
        })
    }

    /// Project a stationary world point into the moving, distorted plate.
    /// Returns None outside the active sensor or when the scan overtakes
    /// the feature and the local time solution is ambiguous.
    pub fn project(&self, point: Vec3) -> Option<Vec2> {
        self.project_raw(point.as_dvec3(), false)
            .map(|p| p.as_vec2())
    }

    fn project_raw(&self, point: DVec3, infinite: bool) -> Option<DVec2> {
        let mut t = 0.;
        for _ in 0..12 {
            let camera = self.model.at(t);
            let inverse = camera.rotation.conjugate();
            let world = if infinite { point } else { point - camera.eye };
            let observation = self.observed(inverse * world)?;
            let moving = self.model.spin.cross(world)
                + if infinite {
                    DVec3::ZERO
                } else {
                    self.model.travel
                };
            let speed = observation.push(inverse * (-moving));
            // Solve t = scan(project(X,t)) instead of assigning the
            // timestamp of a global shutter projection to the feature.
            let slope = 1. - self.scan.dot(speed);
            if slope < 1e-6 || !slope.is_finite() {
                return None;
            }
            let p = observation.pixel;
            let residual = t - self.time(p);
            if residual.abs() < 1e-10 {
                return (p.cmpge(DVec2::ZERO).all() && p.cmple(self.size).all()).then_some(p);
            }
            let next = (t - residual / slope).clamp(-0.5, 0.5);
            if next == t {
                return None;
            }
            t = next;
        }
        None
    }
}

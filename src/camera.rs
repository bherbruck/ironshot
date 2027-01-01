//! Right-handed, Y-up cameras. Angles are radians and distances share one scene unit.
//! Rasterization and primary rays use the same framing and normalized device coordinates.

use std::f32::consts::PI;

use glam::camera::rh::{proj::directx, view as rh_view};
use glam::{Mat4, Quat, Vec2, Vec3};

mod crane;
pub(crate) mod view;
pub use crane::{Crane, crane_spring, crane_travel};
pub use view::{Framing, View, bearing_view};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Projection {
    /// Vertical field of view in radians.
    Perspective { fov_y: f32 },
    /// Vertical extent of the frame in scene units.
    Orthographic { height: f32 },
}

impl Projection {
    /// Apply a positive optical zoom without changing camera position.
    #[must_use]
    pub fn zoomed(self, factor: f32) -> Self {
        match self {
            Self::Perspective { .. } => Self::Perspective {
                fov_y: 2.0 * crate::math::atan(self.half_height() / factor),
            },
            Self::Orthographic { height } => Self::Orthographic {
                height: height / factor,
            },
        }
    }

    /// Half-height at unit depth for perspective, constant half-height for parallel rays.
    fn half_height(self) -> f32 {
        match self {
            Self::Perspective { fov_y } => crate::math::tan(0.5 * fov_y),
            Self::Orthographic { height } => height * 0.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    /// Positive axial clipping distances measured from the eye.
    pub near: f32,
    pub far: f32,
    pub projection: Projection,
    /// Aperture radius in scene units. Zero selects a pinhole.
    pub lens_radius: f32,
    /// Axial focal plane distance. `None` keeps the target in focus.
    pub focus_distance: Option<f32>,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            eye: Vec3::new(3.0, 2.0, 4.0),
            target: Vec3::ZERO,
            up: Vec3::Y,
            near: 0.01,
            far: 1000.0,
            projection: Projection::Perspective {
                fov_y: 40.0_f32.to_radians(),
            },
            lens_radius: 0.0,
            focus_distance: None,
        }
    }
}

impl Camera {
    /// Frame an axis-aligned box, including at every angle of a turntable orbit.
    /// The enclosing sphere leaves a small margin in the narrowest dimension.
    #[must_use]
    pub fn fit(min: Vec3, max: Vec3, aspect: f32) -> Self {
        let camera = Self::default();
        let target = min * 0.5 + max * 0.5;
        let radius = (max - target).length();
        // A point has no intrinsic scale. Keep a representable eye offset.
        let radius = if radius > 0.0 { radius } else { 1.0 };
        let radius = radius.max(target.abs().max_element() * f32::EPSILON * 4.0);
        let angle = (camera.projection.half_height() * aspect.min(1.0)).atan();
        let reach = 1.08 * radius / angle.sin();
        Self {
            eye: target - camera.forward() * reach,
            target,
            near: (reach - radius) * 0.05,
            far: (reach + radius) * 4.0,
            ..camera
        }
    }

    /// Use a physical sensor and lens. Supply sensor height and focal length
    /// in scene units. An f-number of zero closes the pupil to a pinhole.
    #[must_use]
    pub fn photograph(&self, sensor_height: f32, focal_length: f32, f_number: f32) -> Self {
        Self {
            projection: Projection::Perspective {
                fov_y: 2.0 * (sensor_height * 0.5).atan2(focal_length),
            },
            lens_radius: if f_number == 0.0 {
                0.0
            } else {
                0.5 * focal_length / f_number
            },
            ..*self
        }
    }

    /// Switch to a parallel view with the same scale on the target plane.
    #[must_use]
    pub fn orthographic(&self) -> Self {
        if self.is_orthographic() {
            return *self;
        }
        Self {
            projection: Projection::Orthographic {
                height: 2.0 * self.projection.half_height() * self.eye.distance(self.target),
            },
            lens_radius: 0.0,
            ..*self
        }
    }

    pub fn is_orthographic(&self) -> bool {
        matches!(self.projection, Projection::Orthographic { .. })
    }

    /// Reject degenerate camera bases, clipping ranges, projections and focus settings.
    pub fn is_valid(&self) -> bool {
        let Some(forward) = (self.target - self.eye).try_normalize() else {
            return false;
        };
        let Some(up) = self.up.try_normalize() else {
            return false;
        };
        let half = self.projection.half_height();
        forward.cross(up).length_squared() > 1e-12
            && self.near > 0.0
            && self.near < self.far
            && self.far.is_finite()
            && !matches!(self.projection, Projection::Perspective { fov_y } if !(0.0..PI).contains(&fov_y))
            && half > 0.0
            && half.is_finite()
            && half.recip().is_finite()
            && self.lens_radius.is_finite()
            && self.lens_radius >= 0.0
            && self.focus_distance.is_none_or(|d| d.is_finite() && d > 0.0)
    }

    pub fn forward(&self) -> Vec3 {
        (self.target - self.eye).normalize()
    }

    /// Turn about world Y and raise the eye, retaining the distance to the target.
    /// Use the original camera for every frame to avoid drift over a loop.
    #[must_use]
    pub fn orbit(&self, yaw: f32, pitch: f32) -> Self {
        if yaw == 0.0 && pitch == 0.0 {
            return *self;
        }
        let arm = self.eye - self.target;
        let azimuth = crate::math::atan2(arm.x, arm.z) + yaw;
        let elevation = crate::math::atan2(arm.y, crate::math::hypot(arm.x, arm.z));
        let limit = 87.0_f32.to_radians();
        let tilt = (elevation + pitch).clamp(-limit, limit);
        let arm = boom(azimuth, tilt) * arm.length();
        // Carry a banked camera's up vector along the arc to preserve roll.
        let up = if self.up == Vec3::Y {
            self.up
        } else {
            let right = Vec3::new(crate::math::cos(azimuth), 0.0, -crate::math::sin(azimuth));
            Quat::from_axis_angle(right, elevation - tilt) * Quat::from_rotation_y(yaw) * self.up
        };
        Self {
            eye: self.target + arm,
            up,
            ..*self
        }
    }

    /// Translate the eye and aim point together in world units.
    #[must_use]
    pub fn pan(&self, offset: Vec3) -> Self {
        Self {
            eye: self.eye + offset,
            target: self.target + offset,
            ..*self
        }
    }

    /// Scale the distance from the eye to the target by a positive factor,
    /// preserving the focus offset from that target.
    #[must_use]
    pub fn dolly(&self, factor: f32) -> Self {
        let arm = self.eye - self.target;
        Self {
            eye: self.target + arm * factor,
            focus_distance: self
                .focus_distance
                .map(|d| d + (factor - 1.0) * arm.length()),
            ..*self
        }
    }

    /// Move parallel to the sensor so the world point appears at the requested
    /// film coordinates, from (0, 0) at top left to (1, 1) at bottom right.
    pub fn pin_subject(&self, point: Vec3, aspect: f32, uv: Vec2) -> Option<Self> {
        if !self.is_valid() || !aspect.is_finite() || aspect <= 0.0 || !uv.is_finite() {
            return None;
        }
        let rays = self.rays(aspect);
        let projected = rays.project(point)?;
        let scale = if self.is_orthographic() {
            1.0
        } else {
            projected.depth
        };
        let delta = (projected.uv - uv) * (2.0 * scale);
        let shifted = self.pan(rays.horizontal * delta.x - rays.vertical * delta.y);
        shifted.is_valid().then_some(shifted)
    }

    /// Recover a world point from a viewport pick. Pass the normalized pixel center
    /// `((x + 0.5) / width, (y + 0.5) / height)`, with Y increasing down, and the
    /// depth buffer value in 0..=1. Background and invalid depths return `None`.
    pub fn unproject(&self, uv: Vec2, depth: f32, aspect: f32) -> Option<Vec3> {
        if !self.is_valid() || !aspect.is_finite() || aspect <= 0.0 || !(0.0..=1.0).contains(&depth)
        {
            return None;
        }
        let rays = self.rays(aspect);
        let ndc = (uv - Vec2::splat(0.5)) * Vec2::new(2.0, -2.0);
        let lateral = rays.horizontal * ndc.x + rays.vertical * ndc.y;
        let point = if self.is_orthographic() {
            self.eye + lateral + rays.forward * (self.near + depth * (self.far - self.near))
        } else {
            // Reciprocal axial depth interpolates linearly in screen space.
            let axial = self.near / ((1.0 - depth) + depth * (self.near / self.far));
            self.eye + (rays.forward + lateral) * axial
        };
        point.is_finite().then_some(point)
    }

    /// Clip coordinates have positive W in front of the camera. After division,
    /// x and y span -1 to 1 (y up), while z spans 0 at near to 1 at far.
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let projection = match self.projection {
            Projection::Perspective { fov_y } => {
                directx::perspective(fov_y, aspect, self.near, self.far)
            }
            Projection::Orthographic { height } => {
                let y = height * 0.5;
                let x = y * aspect;
                directx::orthographic(-x, x, -y, y, self.near, self.far)
            }
        };
        projection * rh_view::look_at_mat4(self.eye, self.target, self.up.normalize())
    }

    /// Precompute the basis once per frame for primary rays and object picking.
    pub fn rays(&self, aspect: f32) -> CameraRays {
        let forward = self.forward();
        let right = forward.cross(self.up.normalize()).normalize();
        let up = right.cross(forward);
        let half = self.projection.half_height();
        CameraRays {
            eye: self.eye,
            forward,
            horizontal: right * (half * aspect),
            vertical: up * half,
            orthographic: self.is_orthographic(),
            aperture_x: right * self.lens_radius,
            aperture_y: up * self.lens_radius,
            focus: self
                .focus_distance
                .unwrap_or_else(|| self.eye.distance(self.target)),
        }
    }
}

fn boom(yaw: f32, tilt: f32) -> Vec3 {
    let (sy, cy) = crate::math::sin_cos(yaw);
    let (st, ct) = crate::math::sin_cos(tilt);
    Vec3::new(sy * ct, st, cy * ct)
}

/// Cached camera axes shared across an image. Ray origins lie in the eye plane.
#[derive(Debug, Clone, Copy)]
pub struct CameraRays {
    eye: Vec3,
    forward: Vec3,
    horizontal: Vec3,
    vertical: Vec3,
    orthographic: bool,
    aperture_x: Vec3,
    aperture_y: Vec3,
    focus: f32,
}

/// Unclipped image position with a top-left origin and positive axial distance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FramePoint {
    pub uv: Vec2,
    pub depth: f32,
}

impl FramePoint {
    /// Test only the two-dimensional crop, independent of clipping and occlusion.
    pub fn in_frame(self) -> bool {
        self.uv.cmpge(Vec2::ZERO).all() && self.uv.cmple(Vec2::ONE).all()
    }
}

impl CameraRays {
    /// Project a world point for annotation or framing. Points behind the camera
    /// return `None`. Offscreen points keep their coordinates beyond the crop.
    pub fn project(&self, point: Vec3) -> Option<FramePoint> {
        let offset = point - self.eye;
        let depth = offset.dot(self.forward);
        if !depth.is_finite() || depth <= 0.0 {
            return None;
        }
        let scale = if self.orthographic { 0.5 } else { 0.5 / depth };
        let uv = Vec2::splat(0.5)
            + scale
                * Vec2::new(
                    offset.dot(self.horizontal) / self.horizontal.length_squared(),
                    -offset.dot(self.vertical) / self.vertical.length_squared(),
                );
        uv.is_finite().then_some(FramePoint { uv, depth })
    }

    /// Return the origin and unit direction for normalized device coordinates (Y up).
    #[inline]
    pub fn ray(&self, ndc: Vec2) -> (Vec3, Vec3) {
        let offset = self.horizontal * ndc.x + self.vertical * ndc.y;
        if self.orthographic {
            (self.eye + offset, self.forward)
        } else {
            (self.eye, (self.forward + offset).normalize())
        }
    }

    /// Scatter a perspective ray across the pupil using a sample on the unit disk.
    /// The resulting rays for one pixel meet on the same plane of focus.
    #[inline]
    pub fn pupil(&self, ndc: Vec2, disk: Vec2) -> (Vec3, Vec3) {
        if self.orthographic || self.aperture_x == Vec3::ZERO {
            return self.ray(ndc);
        }
        let delta = self.aperture_x * disk.x + self.aperture_y * disk.y;
        let chief = self.forward + self.horizontal * ndc.x + self.vertical * ndc.y;
        (self.eye + delta, (chief * self.focus - delta).normalize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projected_pick_recovers_world_position() {
        let camera = Camera::fit(-Vec3::ONE, Vec3::ONE, 1.6);
        let point = Vec3::new(0.5, -0.25, 0.75);
        for camera in [camera, camera.orthographic()] {
            let ndc = camera.view_projection(1.6).project_point3(point);
            let uv = camera.rays(1.6).project(point).unwrap().uv;
            let world = camera.unproject(uv, ndc.z, 1.6).unwrap();
            assert!(world.abs_diff_eq(point, 2e-5));
            assert!(camera.unproject(uv, f32::INFINITY, 1.6).is_none());
        }
    }

    #[test]
    fn banked_camera_can_pin_a_detail_without_losing_depth() {
        let camera = Camera {
            up: Vec3::new(0.2, 0.8, -0.5),
            ..Camera::default()
        };
        let point = Vec3::new(-0.8, 1.4, 2.2);
        let uv = Vec2::new(0.78, 0.27);
        for camera in [camera, camera.orthographic()] {
            let before = camera.rays(0.67).project(point).unwrap();
            let shifted = camera.pin_subject(point, 0.67, uv).unwrap();
            let after = shifted.rays(0.67).project(point).unwrap();
            assert!(after.in_frame());
            assert!(after.uv.abs_diff_eq(uv, 1e-5));
            assert!((before.depth - after.depth).abs() < 1e-5);
            assert!(camera.forward().abs_diff_eq(shifted.forward(), 1e-5));
            assert!(camera.pin_subject(camera.eye, 0.67, uv).is_none());
        }
    }

    #[test]
    fn dolly_preserves_focus_offset() {
        let camera = Camera {
            eye: Vec3::Z * 4.0,
            focus_distance: Some(3.72),
            ..Camera::default()
        };
        let moved = camera.orbit(PI * 0.5, 0.0).dolly(0.5).pan(Vec3::Y);
        assert!(moved.eye.abs_diff_eq(Vec3::new(2.0, 1.0, 0.0), 1e-5));
        assert!((moved.focus_distance.unwrap() - 1.72).abs() < 1e-5);
    }

    #[test]
    fn rays_and_clip_matrices_agree() {
        let camera = Camera::default();
        for camera in [camera, camera.orthographic()] {
            for aspect in [0.5, 1.0, 2.1] {
                let rays = camera.rays(aspect);
                let matrix = camera.view_projection(aspect);
                for p in [Vec2::ZERO, Vec2::ONE, Vec2::new(-0.8, 0.2)] {
                    let (origin, direction) = rays.ray(p);
                    let ndc = matrix.project_point3(origin + direction * 4.0);
                    assert!(ndc.truncate().abs_diff_eq(p, 1e-5));
                    assert!((0.0..1.0).contains(&ndc.z));
                    assert!((direction.length() - 1.0).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn proportional_sensor_and_lens_preserve_framing() {
        let a = Camera::default().photograph(0.024, 0.050, 2.0);
        let b = Camera::default().photograph(0.048, 0.100, 2.0);
        assert_eq!(a.projection, b.projection);
        assert_eq!(a.lens_radius, 0.0125);
        assert_eq!(b.lens_radius, 2.0 * a.lens_radius);
        let Projection::Perspective { fov_y } = a.projection else {
            unreachable!()
        };
        assert!((fov_y.to_degrees() - 26.9915).abs() < 0.001);
    }

    #[test]
    fn pupil_rays_meet_at_selected_depth() {
        let camera = Camera {
            focus_distance: Some(2.5),
            ..Camera::default().photograph(24.0, 50.0, 8.0)
        };
        let rays = camera.rays(1.5);
        let at_focus = |disk| {
            let (origin, direction) = rays.pupil(Vec2::new(-0.3, 0.75), disk);
            origin + direction * (2.5 / direction.dot(camera.forward()))
        };
        assert!(at_focus(Vec2::X).abs_diff_eq(at_focus(-Vec2::Y), 1e-5));
    }

    #[test]
    fn bounds_remain_visible_through_orbit() {
        let min = Vec3::new(-8.0, -1.0, 2.0);
        let max = Vec3::new(3.0, 6.0, 4.0);
        for aspect in [0.4, 1.0, 2.4] {
            let base = Camera::fit(min, max, aspect);
            assert_eq!(base.orbit(0.0, 0.0), base);
            for tick in 0..20 {
                let camera = base.orbit(tick as f32 * PI / 10.0, 0.0);
                assert!(camera.is_valid());
                let matrix = camera.view_projection(aspect);
                for x in [min.x, max.x] {
                    for y in [min.y, max.y] {
                        for z in [min.z, max.z] {
                            let ndc = matrix.project_point3(Vec3::new(x, y, z));
                            assert!(ndc.x.abs() < 1.0 && ndc.y.abs() < 1.0);
                            assert!((0.0..1.0).contains(&ndc.z));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn rejects_degenerate_camera_settings() {
        let c = Camera::default();
        for invalid in [
            Camera { eye: c.target, ..c },
            Camera {
                up: c.forward(),
                ..c
            },
            Camera { near: c.far, ..c },
            Camera {
                far: f32::INFINITY,
                ..c
            },
            Camera {
                projection: Projection::Perspective { fov_y: PI },
                ..c
            },
            Camera {
                projection: Projection::Orthographic { height: 0.0 },
                ..c
            },
            Camera {
                focus_distance: Some(f32::NAN),
                ..c
            },
        ] {
            assert!(!invalid.is_valid());
        }
    }
}

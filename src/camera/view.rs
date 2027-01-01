//! Convert absolute animation time and pointer offsets into a repeatable view.

use crate::{Camera, Projection, demo};
use glam::{Quat, Vec2};

/// Translation in screen widths and heights, and roll about the optical axis.
/// Applied after orbit and zoom so framing is independent of CAD units.
#[derive(Clone, Copy, Debug, Default)]
pub struct Framing {
    pub shift: Vec2,
    pub roll: f32,
    /// Disable automatic turntable motion for static viewer models.
    pub fixed: bool,
}

impl Framing {
    pub fn apply(self, camera: &mut Camera, aspect: f32) {
        if self.shift == Vec2::ZERO && self.roll == 0. {
            return;
        }
        let forward = camera.forward();
        let up = Quat::from_axis_angle(forward, self.roll) * camera.up;
        let right = forward.cross(up).normalize();
        camera.up = right.cross(forward);
        let height = match camera.projection {
            Projection::Perspective { fov_y } => {
                2. * camera.eye.distance(camera.target) * (0.5 * fov_y).tan()
            }
            Projection::Orthographic { height } => height,
        };
        let shift = (right * self.shift.x * aspect + camera.up * self.shift.y) * height;
        camera.eye -= shift;
        camera.target -= shift;
    }
}

/// Camera offsets from an authored, fitted or animated pose.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub aspect: f32,
    /// Eye rotation in radians toward screen right and screen up.
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    pub ortho: bool,
}

/// The bearing demo's camera, rotated to fill portrait viewports.
#[must_use]
pub fn bearing_view(aspect: f32) -> Camera {
    if aspect < 0.91 {
        // On portrait displays the assembly opens along the long axis.
        // Keep the parts clear of the touch controls above the image.
        let mut portrait = demo::camera(aspect.recip());
        portrait.up = portrait.forward().cross(portrait.up).normalize();
        if let Projection::Perspective { fov_y } = &mut portrait.projection {
            *fov_y = 2. * ((0.5 * *fov_y).tan() * 1.12 / aspect).atan();
        }
        portrait
    } else {
        demo::camera(aspect)
    }
}

#[cfg(any(test, all(feature = "browser", target_arch = "wasm32")))]
pub(crate) fn pose(scene: &mut crate::Scene, demo: bool, phase: f32, view: View) -> Camera {
    use std::f32::consts::TAU;
    let camera = if demo {
        demo::animate(scene, phase);
        bearing_view(view.aspect)
    } else {
        let base = scene.bounds().map_or_else(Camera::default, |(min, max)| {
            Camera::fit(min, max, view.aspect)
        });
        base.orbit(TAU * phase.rem_euclid(1.0), 0.0)
    };

    view.adjust(camera)
}

impl View {
    /// Orbit along the camera's image axes and apply optical magnification.
    #[must_use]
    pub fn adjust(self, mut camera: Camera) -> Camera {
        let view = self;
        // Use the shot's image axes, even when the authored camera is banked.
        // Rotate the up vector with the eye to avoid a flip at vertical angles.
        if view.yaw != 0.0 || view.pitch != 0.0 {
            let forward = camera.forward();
            let right = forward.cross(camera.up).normalize();
            let up = right.cross(forward);
            let rotation =
                Quat::from_axis_angle(up, view.yaw) * Quat::from_axis_angle(right, -view.pitch);
            camera.eye = camera.target + rotation * (camera.eye - camera.target);
            camera.up = rotation * up;
        }
        if view.ortho {
            camera = camera.orthographic();
        }
        // Optical zoom keeps the fitted clipping planes and the orbit radius fixed.
        if view.zoom != 1.0 {
            let zoom = view.zoom.clamp(0.05, 100.0);
            match &mut camera.projection {
                Projection::Perspective { fov_y } => {
                    *fov_y = 2.0 * ((0.5 * *fov_y).tan() / zoom).atan()
                }
                Projection::Orthographic { height } => *height /= zoom,
            }
        }
        camera
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Instance, Material, Scene, geometry};
    use glam::{Mat4, Vec3};
    use std::f32::consts::TAU;

    const HOME: View = View {
        aspect: 1.5,
        yaw: 0.0,
        pitch: 0.0,
        zoom: 1.0,
        ortho: false,
    };

    #[test]
    fn framing_uses_the_rolled_camera_axes_and_preserves_distance() {
        for ortho in [false, true] {
            let mut camera = View { ortho, ..HOME }.adjust(demo::camera(1.5));
            let original = camera;
            let height = match camera.projection {
                Projection::Perspective { fov_y } => {
                    2. * camera.eye.distance(camera.target) * (0.5 * fov_y).tan()
                }
                Projection::Orthographic { height } => height,
            };
            Framing {
                shift: Vec2::new(0.25, -0.125),
                roll: TAU / 4.,
                fixed: true,
            }
            .apply(&mut camera, 1.5);
            let delta = original.target - camera.target;
            let right = camera.forward().cross(camera.up).normalize();
            assert!(camera.forward().abs_diff_eq(original.forward(), 1e-5));
            assert!(camera.up.dot(original.up).abs() < 1e-5);
            assert!((delta.dot(right) / height - 0.375).abs() < 1e-5);
            assert!((delta.dot(camera.up) / height + 0.125).abs() < 1e-5);
            assert!(camera.is_valid());
        }
    }
    #[test]
    fn drag_follows_the_banked_shot_and_seeking_restores_it() {
        let mut scene = demo::scene().unwrap();
        let home = pose(&mut scene, true, 0.0, HOME);
        assert_eq!(home, demo::camera(HOME.aspect));
        let start = scene.instances[0].transform;
        let right = home.forward().cross(home.up).normalize();
        let yaw = pose(&mut scene, true, 0.5, View { yaw: 0.4, ..HOME });
        assert_ne!(scene.instances[0].transform, start);
        assert!((-yaw.forward().dot(right) - 0.4_f32.sin()).abs() < 1e-5);
        assert!(yaw.up.abs_diff_eq(home.up, 1e-5));
        let pitch = pose(&mut scene, true, 0.25, View { pitch: 0.4, ..HOME });
        assert!((-pitch.forward().dot(home.up) - 0.4_f32.sin()).abs() < 1e-5);
        assert!(pitch.forward().dot(right).abs() < 1e-5);
        assert_eq!(pose(&mut scene, true, 1.0, HOME), home);
        assert_eq!(scene.instances[0].transform, start);
    }

    #[test]
    fn turntable_orbits_the_import_without_moving_geometry() {
        let mut scene = Scene::default();
        let offset = Vec3::new(1.5, -0.25, 2.0);
        let matrix = Mat4::from_translation(offset);
        let mesh = geometry::cuboid(Vec3::ONE).unwrap();
        scene.push(Instance::new(mesh, Material::default()).with_transform(matrix));
        let home = pose(&mut scene, false, 0.0, HOME);
        let other = pose(&mut scene, false, 0.5, HOME);
        assert_eq!(other.target, offset);
        assert_ne!(other.eye, home.eye);
        assert_eq!(home, pose(&mut scene, false, 1.0, HOME));
        assert_eq!(scene.instances[0].transform, matrix);

        for ortho in [false, true] {
            let view = View { ortho, ..HOME };
            let base = pose(&mut scene, false, 0.2, view);
            let zoomed = pose(&mut scene, false, 0.2, View { zoom: 2.0, ..view });
            assert_eq!(zoomed.is_orthographic(), ortho);
            assert_eq!(zoomed.eye, base.eye);
            let sample = |c: Camera| {
                c.view_projection(view.aspect)
                    .project_point3(offset + Vec3::X * 0.5)
            };
            let a = sample(base);
            let b = sample(zoomed);
            assert!((a.truncate() * 2.0).abs_diff_eq(b.truncate(), 1e-5));
            assert!((a.z - b.z).abs() < 1e-5);
            assert!((0.0..1.0).contains(&b.z));
        }
    }
}

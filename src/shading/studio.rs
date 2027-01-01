//! Y-up procedural HDR studio adapted from Bloodshot's src/linux/trace/dome.c.
use super::Material;
use glam::Vec3;
use std::f32::consts::{PI, TAU};

/// Softboxes, strip lights and a warm ceiling diffuser around the Y axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Studio {
    /// Linear multiplier for the dome alone.
    pub intensity: f32,
    /// Right-handed radians around +Y.
    pub rotation: f32,
}

impl Default for Studio {
    fn default() -> Self {
        Self {
            intensity: 1.0,
            rotation: 0.0,
        }
    }
}

impl Studio {
    pub(super) fn is_valid(self) -> bool {
        self.rotation.is_finite() && self.intensity.is_finite() && self.intensity >= 0.0
    }

    /// Incident radiance from a world-space unit direction.
    pub fn radiance(self, direction: Vec3) -> Vec3 {
        self.sample(direction, 0.0)
    }

    pub(super) fn reflection(self, mat: &Material, n: Vec3, view: Vec3) -> Vec3 {
        let dir = (-view).reflect(n);
        let cosine = n.dot(view).clamp(0.0, 1.0);
        let edge = (1.0 - cosine).powi(5);
        let f = mat.f0().lerp(Vec3::ONE, edge * (1.0 - mat.roughness));
        let diffuse = mat.albedo
            * (1. - super::dielectric(mat.base_ior))
            * (1. - edge * (1. - mat.roughness))
            * (1.0 - mat.metallic)
            * 0.48
            * self.intensity;
        let (f, diffuse) = mat.film_response(cosine, f, diffuse, 0.48 * self.intensity);
        let mut color = diffuse + f * self.sample(dir, mat.alpha());
        if mat.clearcoat > 0.0 {
            let w = mat.clearcoat * (edge + super::dielectric(mat.coat_ior) * (1.0 - edge));
            color = color.lerp(self.sample(dir, super::slope(mat.coat_roughness)), w);
        }
        color
    }

    fn sample(self, d: Vec3, slope: f32) -> Vec3 {
        let az = (crate::math::atan2(d.x, d.z) - self.rotation + PI).rem_euclid(TAU) - PI;
        let el = crate::math::asin(d.y.clamp(-1.0, 1.0));
        room(az, el, slope) * self.intensity
    }
}

// Approximate the reflection cone by broadening each panel's edge while
// reducing the peak of narrow strips to preserve integrated brightness.
fn room(az: f32, el: f32, slope: f32) -> Vec3 {
    let panel = |x: f32, center: f32, radius: f32, feather: f32| {
        let width = (radius * radius + slope * slope).sqrt();
        let fade = feather + slope;
        let t = ((width + fade - (x - center).abs()) / (2.0 * fade)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t) * radius / width
    };
    // Longitude wraps behind the camera, including the widened fringes.
    let angular = |center: f32, radius: f32, feather: f32| {
        let distance = (az - center).abs();
        panel(distance.min(TAU - distance), 0.0, radius, feather)
    };
    let silver = Vec3::new(0.82, 0.91, 1.0);
    let silk = Vec3::new(1.0, 0.88, 0.71);
    let ribs = 0.5 + 0.5 * crate::math::cos(36.0 * az) / (1.0 + 1300.0 * slope * slope);
    let room = 0.028 + 0.13 * panel(el, 0.14, 0.33, 0.22) * (0.25 + 0.75 * ribs);
    let mut light = room * silver;
    if crate::math::sin(el) > 0.08 {
        let (sin, cos) = crate::math::sin_cos(az);
        let x = sin / crate::math::tan(el);
        let z = cos / crate::math::tan(el);
        let grid = 1.0 - 0.77 * panel(crate::math::sin(5.5 * z).abs(), 0.0, 0.055, 0.048);
        light += silk * (2.1 + 1.6 * grid) * panel(x, -0.28, 0.78, 0.12) * panel(z, 0.0, 1.2, 0.22);
        light += 8.0 * silver * panel(x, 1.05, 0.065, 0.026) * panel(z, 0.0, 1.6, 0.15);
        light += 0.38 * silver * panel(x, -1.6, 0.28, 0.26) * panel(z, 0.0, 2.0, 0.22);
    }
    let tall = panel(el, 0.21, 0.66, 0.13);
    let scrim = angular(-0.91, 0.38, 0.09) * (0.32 + 0.68 * angular(-0.70, 0.23, 0.19));
    let flags = 1.0 - 0.91 * angular(-1.086, 0.020, 0.009) - 0.76 * angular(-0.644, 0.009, 0.006);
    light += silver * 3.3 * scrim * tall * flags;
    let strip = 1.51 + 0.32 * el * el;
    light += silk
        * tall
        * (5.1 * angular(strip, 0.051, 0.025) + 1.8 * angular(strip + 0.106, 0.012, 0.010));
    light += silver * 6.8 * angular(-2.14, 0.078, 0.018) * panel(el, 0.23, 0.79, 0.12);
    light += silk * 0.88 * angular(2.54, 0.32, 0.14) * panel(el, 0.11, 0.49, 0.14);
    light +=
        silver * (0.25 + 1.55 * panel(el, 0.22, 0.023, 0.012)) * angular(0.39, 0.22, 0.036) * tall;
    // Curved traveling reflection of an overhead ribbon in the polished shoulder.
    light += 4.4
        * silk
        * panel(el, 0.54 + 0.16 * crate::math::cos(az * 2.0), 0.035, 0.027)
        * angular(0.24, 1.47, 0.31);

    light
}

#[cfg(test)]
mod tests {
    use super::super::Lighting;
    use super::*;
    use glam::Quat;

    #[test]
    fn studio_is_optional_and_rotates_around_y() {
        let mut lighting = Lighting::default();
        assert_eq!(lighting.environment(Vec3::Y), lighting.ambient);
        let studio = Studio {
            intensity: 0.5,
            rotation: 1.5,
        };
        lighting.studio = Some(studio);
        assert!(lighting.is_valid());
        let dir = Vec3::new(-0.9, 0.25, 0.8).normalize();
        let rotated = Quat::from_rotation_y(studio.rotation) * dir;
        let target = Studio::default().radiance(dir) * 0.5 + lighting.ambient;
        assert!(lighting.environment(rotated).abs_diff_eq(target, 1e-5));
        lighting.studio = Some(Studio {
            intensity: -1.0,
            ..studio
        });
        assert!(!lighting.is_valid());
    }

    #[test]
    fn roughness_softens_the_specular_strip_and_wraps_longitude() {
        assert!(room(-2.14, 0.0, 0.0).x > 5.5);
        assert!(room(-2.14, 0.0, 0.25).x < 2.0);
        assert!(room(-2.3, 0.0, 0.25).x > room(-2.3, 0.0, 0.0).x);
        for slope in [0.0, 0.25, 0.6, 1.0] {
            let left = room(-PI, 0.05, slope);
            let right = room(PI, 0.05, slope);
            assert!(left.abs_diff_eq(right, 1e-5));
        }
    }
}

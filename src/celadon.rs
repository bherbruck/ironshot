//! Rust adaptation of Anomaly's MIT-licensed Bloodshot flagship Celadon.
//! Source: src/examples/flagship/celadon.blood at b3410cf. Units are 100 mm.
use crate::{Camera, Instance, Material, Scene, geometry, shading::AreaLight};
use glam::{Mat4, Vec3, vec2, vec3};

/// The four controls on the original film. Time is measured in seconds.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub lift: f32,
    pub key_x: f32,
    pub key_width: f32,
    pub glaze: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lift: 0.22,
            key_x: -2.85,
            key_width: 2.9,
            glaze: 0.215,
        }
    }
}

fn card(center: Vec3, width: f32, height: f32, flux: Vec3) -> AreaLight {
    let back = (center - vec3(0., 0.78, 0.)).normalize();
    let across = Vec3::Y.cross(back).normalize();
    let up = back.cross(across);
    AreaLight {
        two_sided: true,
        ..AreaLight::from_flux(center, across * width, up * height, flux)
    }
}

impl Settings {
    /// Build the turned stoneware, metal foot, studio sweep and two softboxes.
    pub fn scene(self) -> Result<Scene, String> {
        if !(0.0..=0.5).contains(&self.lift)
            || !(-5.0..=5.0).contains(&self.key_x)
            || !(0.5..=6.0).contains(&self.key_width)
            || !(0.05..=0.8).contains(&self.glaze)
        {
            return Err("Celadon settings outside the film's control ranges".into());
        }
        let cup = geometry::lathe(
            &[
                vec2(0., 0.064),
                vec2(0.48, 0.064),
                vec2(0.52, 0.048),
                vec2(0.54, 0.003),
                vec2(0.55, 0.),
                vec2(0.61, 0.),
                vec2(0.62, 0.008),
                vec2(0.627, 0.077),
                vec2(0.66, 0.114),
                vec2(0.733, 0.16),
                vec2(0.815, 0.26),
                vec2(0.90, 0.40),
                vec2(0.97, 0.59),
                vec2(1.011, 0.82),
                vec2(1.036, 1.06),
                vec2(1.051, 1.275),
                vec2(1.049, 1.287),
                vec2(1.042, 1.297),
                vec2(1.028, 1.304),
                vec2(1.013, 1.302),
                vec2(1.002, 1.294),
                vec2(0.996, 1.28),
                vec2(0.979, 1.061),
                vec2(0.95, 0.83),
                vec2(0.901, 0.61),
                vec2(0.839, 0.45),
                vec2(0.758, 0.33),
                vec2(0.672, 0.255),
                vec2(0.56, 0.204),
                vec2(0.41, 0.179),
                vec2(0.27, 0.172),
                vec2(0., 0.172),
            ],
            144,
        )
        .map_err(|e| e.to_string())?;
        let mut profile = Vec::with_capacity(37);
        let bevel = 0.006;
        for i in 0..4 {
            let r = if i < 2 { 0.644 - bevel } else { 0.611 + bevel };
            let y = if i == 0 || i == 3 {
                bevel - 0.0185
            } else {
                0.0185 - bevel
            };
            for j in 0..=8 {
                let a = (i as f32 - 1. + j as f32 / 8.) * std::f32::consts::FRAC_PI_2;
                profile.push(vec2(r + bevel * a.cos(), y + bevel * a.sin()));
            }
        }
        profile.push(profile[0]);
        let foot = geometry::lathe(&profile, 144).map_err(|e| e.to_string())?;
        let sweep = geometry::cyclorama(30., 10., -8., 3.6, 12.).map_err(|e| e.to_string())?;
        let mut scene = Scene::default();
        scene.push(Instance::new(
            cup,
            Material {
                albedo: vec3(0.219, 0.415, 0.36),
                roughness: 0.4,
                base_ior: 1.46,
                clearcoat: 0.36,
                coat_roughness: self.glaze,
                coat_ior: 1.49,
                ..Material::default()
            },
        ));
        scene.push(
            Instance::new(
                foot,
                Material {
                    albedo: vec3(0.76, 0.39, 0.122),
                    metallic: 1.,
                    roughness: 0.23,
                    ..Material::default()
                },
            )
            .with_transform(Mat4::from_translation(Vec3::Y * 0.055)),
        );
        scene.push(Instance::new(
            sweep,
            Material {
                albedo: vec3(0.029, 0.038, 0.057),
                roughness: 0.69,
                ..Material::default()
            },
        ));
        let light = &mut scene.lighting;
        light.lights.clear();
        light.ambient = vec3(0.032, 0.038, 0.043);
        light.background = light.ambient;
        light.exposure = 1.15_f32.log2();
        light.areas = vec![
            card(
                vec3(self.key_x, 4.12, 2.45),
                self.key_width,
                3.85,
                vec3(159., 146., 116.),
            ),
            card(vec3(2.89, 3.38, -1.09), 0.83, 3.43, vec3(91., 105., 128.)),
        ];
        Ok(scene)
    }

    /// Evaluate the two-second camera move at a normalized film time.
    #[must_use]
    pub fn camera(self, phase: f32) -> Camera {
        let t = ((2. * phase - self.lift) / 1.48).clamp(0., 1.);
        // Invert the time coordinate of the (.38, 0), (.21, 1) easing curve.
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..24 {
            let s = (lo + hi) * 0.5;
            let x = 3. * s * (1. - s) * ((1. - s) * 0.38 + s * 0.21) + s * s * s;
            if x < t {
                lo = s;
            } else {
                hi = s;
            }
        }
        let u = lo * lo * (3. - 2. * lo);
        let eye = vec3(-1.67 + 2.96 * u, 1.91 + 1.16 * u, 5.58 - 1.28 * u);
        let target = vec3(0., 0.595 + 0.084 * u, 0.);
        let lip = vec3(eye.x, 0., eye.z).normalize() * 1.024 + Vec3::Y * 1.30;
        Camera {
            eye,
            target,
            focus_distance: Some((lip - eye).dot((target - eye).normalize())),
            ..Camera::default()
        }
        .photograph(0.24, 0.49, 5.6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lift_and_fixed_flux() {
        let film = Settings::default();
        assert_eq!(film.camera(0.).eye, film.camera(0.11).eye);
        assert!(film.camera(0.85).eye.distance(vec3(1.29, 3.07, 4.30)) < 1e-5);
        let mid = film.camera(57. / 120.);
        assert!(mid.is_valid() && mid.focus_distance.unwrap() < mid.eye.distance(mid.target));
        let scene = film.scene().unwrap();
        assert!(scene.lighting.is_valid());
        assert_eq!(scene.instances.len(), 3);
        let wide = Settings {
            key_width: 4.8,
            ..film
        }
        .scene()
        .unwrap();
        let power = |scene: &Scene| {
            let key = &scene.lighting.areas[0];
            key.radiance * key.area()
        };
        assert!(power(&scene).distance(power(&wide)) < 1e-4);
        assert!(Settings { glaze: 0., ..film }.scene().is_err());
    }
}

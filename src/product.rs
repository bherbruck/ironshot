//! Scale-independent studio rigs for product photography.
use crate::{Instance, Material, Mesh, Scene, Studio, shading::AreaLight};
use glam::{Vec3, vec3};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rig {
    /// Large warm key, cool fill and thin rear rim.
    Softbox,
    /// Narrow light cards on a dark set, useful for polished metal.
    Strip,
    /// Focused warm ellipse and blue strip for high-contrast metal finishes.
    Focus,
    /// Broad white diffuser with a bright neutral backdrop.
    Catalog,
}

impl Rig {
    /// Surround the current visible bounds. Call before animation to keep
    /// lights fixed. Return false for an empty scene or degenerate bounds.
    pub fn apply(self, scene: &mut Scene) -> bool {
        let Some((min, max)) = scene.bounds() else {
            return false;
        };
        let center = min * 0.5 + max * 0.5;
        let radius = (max - center).length();
        if !radius.is_finite() || radius <= 0.0 {
            return false;
        }
        // Scale the emitter areas and their squared distances together.
        // Radiance, angular spread and apparent size then stay unchanged.
        let axes = |offset: Vec3, width: f32, height: f32| {
            let inward = -offset.normalize();
            let right = Vec3::Y.cross(inward).normalize();
            let up = inward.cross(right);
            (
                center + radius * offset,
                right * (width * radius),
                up * (height * radius),
            )
        };
        let card = |offset, width, height, radiance| {
            let (origin, u, v) = axes(offset, width, height);
            AreaLight::new(origin, u, v, radiance)
        };
        let light = &mut scene.lighting;
        light.areas.clear();
        light.lights.clear();
        light.punctual.clear();
        light.hdri = None;
        let (bg, fill, strength, panels) = match self {
            Self::Softbox => (
                vec3(0.035, 0.047, 0.07),
                0.035,
                0.18,
                [
                    card(vec3(-1.6, 2.2, 1.3), 2.6, 1.45, vec3(9., 8.4, 7.5)),
                    card(vec3(2.4, 0.9, 0.4), 0.72, 2.3, vec3(4.2, 5.7, 8.)),
                    card(vec3(0.4, 1.75, -1.95), 3.4, 0.6, vec3(8., 9., 10.)),
                ],
            ),
            Self::Strip => (
                vec3(0.007, 0.01, 0.019),
                0.012,
                0.24,
                [
                    card(vec3(-2.2, 1.2, 1.25), 0.45, 3.2, vec3(12., 15., 20.)),
                    card(vec3(1.7, 0.45, -1.7), 0.5, 3.0, vec3(22., 13., 6.)),
                    card(vec3(0.05, 2.4, 0.4), 3.2, 0.42, vec3(12., 12., 12.)),
                ],
            ),
            Self::Focus => {
                // A high rear key reflects across horizontal machined faces.
                // The cool strip outlines shoulders. Keep the front card broad
                // and dim so it reveals the bore without flattening the rim.
                let (origin, u, v) = axes(vec3(-1.03, 1.74, -2.08), 2.65, 1.65);
                let key = AreaLight::ellipse(origin, u, v, vec3(1.8, 1.52, 1.23))
                    .with_spread(62_f32.to_radians());
                let rim = card(vec3(2.0, 0.5, -1.42), 0.32, 2.85, vec3(1.6, 3.0, 4.6))
                    .with_spread(82_f32.to_radians());
                let front = card(vec3(-1.25, 0.32, 2.35), 1.1, 2.7, vec3(2.5, 2.62, 2.9));
                (vec3(0.004, 0.007, 0.014), 0.009, 0.15, [key, rim, front])
            }
            Self::Catalog => (
                Vec3::splat(2.5),
                0.35,
                0.1,
                [
                    card(vec3(-1.6, 2.1, 1.1), 3.2, 2.4, Vec3::splat(6.)),
                    card(vec3(2.3, 0.9, 1.2), 2.2, 2.4, Vec3::splat(3.)),
                    card(vec3(0.2, 2.1, -1.65), 3., 1.7, Vec3::splat(4.)),
                ],
            ),
        };
        light.background = bg;
        light.ambient = Vec3::splat(fill);
        light.studio = Some(Studio {
            intensity: strength,
            rotation: 0.,
        });
        light.areas.extend(panels);
        true
    }
}

/// Override each panel's full beam angle (in degrees) or aperture shape.
/// Changing the shape preserves the flux of each emitting side. Returns
/// false without changing the rig if any resulting panel is invalid.
pub fn override_panels(
    lighting: &mut crate::Lighting,
    spread: Option<f32>,
    shape: Option<crate::shading::AreaShape>,
) -> bool {
    if spread.is_some_and(|s| !(s > 0. && s <= 180.)) {
        return false;
    }
    let adjust = |mut panel: AreaLight| {
        if let Some(degrees) = spread {
            panel.spread = degrees.to_radians();
        }
        if let Some(aperture) = shape
            && aperture != panel.shape
        {
            let old = panel.area();
            panel.shape = aperture;
            panel.radiance *= old / panel.area();
        }
        panel
    };
    if !lighting.areas.iter().copied().all(|p| adjust(p).is_valid()) {
        return false;
    }
    for panel in &mut lighting.areas {
        *panel = adjust(*panel);
    }
    true
}

/// Place a horizontal receiver below the scene and return its picking ID.
/// Fit the camera to the subject before adding this plane.
pub fn ground(scene: &mut Scene, material: Material) -> Option<u32> {
    let (lo, hi) = scene.bounds()?;
    let radius = (hi - lo).length();
    if !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    let center = (lo * 0.5 + hi * 0.5).with_y(lo.y - radius * 1e-5);
    let x = Vec3::X * radius * 8.;
    let z = Vec3::Z * radius * 8.;
    let mesh = Mesh::new(
        vec![
            center - x - z,
            center - x + z,
            center + x + z,
            center + x - z,
        ],
        vec![[0, 1, 2], [2, 3, 0]],
    )
    .ok()?;
    Some(scene.push(Instance::new(mesh, material)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aperture_overrides_conserve_power_and_reject_invalid_updates() {
        use crate::shading::AreaShape;
        let mut scene = Scene::default();
        scene.push(Instance::new(
            crate::geometry::cuboid(Vec3::ONE).unwrap(),
            Material::default(),
        ));
        assert!(Rig::Focus.apply(&mut scene));
        let lights = &mut scene.lighting;
        let original = lights.clone();
        for degrees in [0., -30., 181., f32::NAN] {
            assert!(!override_panels(
                lights,
                Some(degrees),
                Some(AreaShape::Ellipse)
            ));
            assert_eq!(*lights, original);
        }
        for shape in [AreaShape::Ellipse, AreaShape::Rectangle] {
            assert!(override_panels(lights, Some(80.), Some(shape)));
            for (p, old) in lights.areas.iter().zip(&original.areas) {
                assert_eq!(p.shape, shape);
                assert_eq!(p.spread, 80_f32.to_radians());
                assert!((p.radiance * p.area()).abs_diff_eq(old.radiance * old.area(), 1e-5));
            }
        }
    }
    use crate::shading::AreaShape;
    use glam::{Mat4, Vec2};

    fn focused_scene(center: Vec3, size: f32) -> Scene {
        let mut scene = Scene::default();
        scene.push(
            Instance::new(
                crate::geometry::cuboid(Vec3::splat(size)).unwrap(),
                Material::default(),
            )
            .with_transform(Mat4::from_translation(center)),
        );
        assert!(Rig::Focus.apply(&mut scene));
        scene.validate().unwrap();
        scene
    }

    #[test]
    fn focus_shapes_the_key_and_rim_but_keeps_a_broad_fill() {
        let scene = focused_scene(Vec3::ZERO, 1.);
        let [key, rim, fill] = scene.lighting.areas.as_slice() else {
            panic!("expected three lights");
        };
        assert_eq!(key.shape, AreaShape::Ellipse);
        assert!(key.radiance.x > key.radiance.z);
        assert!(rim.radiance.z > rim.radiance.x);
        assert!(rim.v.length() > 6. * rim.u.length());
        for panel in [key, rim] {
            let peak = panel.spread_gain(1.);
            assert!(peak > 1. && (panel.radiance * peak).max_element() < 32.);
            assert_eq!(panel.spread_gain(0.5), 0.);
            // At half the cone radius on a flat target, gain drops by half.
            let slope = 0.5 * (0.5 * panel.spread).tan();
            let cosine = (1. + slope * slope).sqrt().recip();
            assert!((panel.spread_gain(cosine) / peak - 0.5).abs() < 1e-5);
        }
        assert_eq!(fill.spread_gain(0.5), 1.);
    }

    #[test]
    fn focus_preserves_solid_angle_and_radiance_across_model_units() {
        let reference = focused_scene(Vec3::ZERO, 1.);
        let uv = Vec2::new(0.31, 0.69);
        for size in [1. / 32., 32.] {
            let center = vec3(-3., 1., 2.) * size;
            let scaled = focused_scene(center, size);
            for (a, b) in reference.lighting.areas.iter().zip(&scaled.lighting.areas) {
                let (dir, distance, color, pdf) = a.sample(Vec3::ZERO, uv).unwrap();
                let (ray, travel, rgb, density) = b.sample(center, uv).unwrap();
                assert!(ray.abs_diff_eq(dir, 1e-5));
                assert!((travel / size - distance).abs() < 1e-5);
                assert!((density / pdf - 1.).abs() < 1e-5);
                assert!(rgb.min_element() > 0. && rgb.abs_diff_eq(color, 1e-4));
            }
        }
    }

    #[test]
    fn rigs_surround_the_subject() {
        let mut scene = Scene::default();
        assert!(!Rig::Catalog.apply(&mut scene));
        scene.push(Instance::new(
            crate::geometry::cuboid(Vec3::ONE).unwrap(),
            Material::default(),
        ));
        for rig in [Rig::Softbox, Rig::Strip, Rig::Catalog, Rig::Focus] {
            assert!(rig.apply(&mut scene));
            assert_eq!(scene.lighting.areas.len(), 3);
            scene.validate().unwrap();
        }
        assert_eq!(ground(&mut scene, Material::default()), Some(2));
        scene.validate().unwrap();
    }
}

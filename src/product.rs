//! Scale-independent studio rigs for product photography.
use crate::{Instance, Material, Mesh, Scene, Studio, shading::AreaLight};
use glam::{Vec3, vec3};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rig {
    /// Large warm key, cool fill and thin rear rim.
    Softbox,
    /// Narrow light cards on a dark set, useful for polished metal.
    Strip,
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
                    (vec3(-1.6, 2.2, 1.3), 2.6, 1.45, vec3(9., 8.4, 7.5)),
                    (vec3(2.4, 0.9, 0.4), 0.72, 2.3, vec3(4.2, 5.7, 8.)),
                    (vec3(0.4, 1.75, -1.95), 3.4, 0.6, vec3(8., 9., 10.)),
                ],
            ),
            Self::Strip => (
                vec3(0.007, 0.01, 0.019),
                0.012,
                0.24,
                [
                    (vec3(-2.2, 1.2, 1.25), 0.45, 3.2, vec3(12., 15., 20.)),
                    (vec3(1.7, 0.45, -1.7), 0.5, 3.0, vec3(22., 13., 6.)),
                    (vec3(0.05, 2.4, 0.4), 3.2, 0.42, vec3(12., 12., 12.)),
                ],
            ),
            Self::Catalog => (
                Vec3::splat(2.5),
                0.35,
                0.1,
                [
                    (vec3(-1.6, 2.1, 1.1), 3.2, 2.4, Vec3::splat(6.)),
                    (vec3(2.3, 0.9, 1.2), 2.2, 2.4, Vec3::splat(3.)),
                    (vec3(0.2, 2.1, -1.65), 3., 1.7, Vec3::splat(4.)),
                ],
            ),
        };
        light.background = bg;
        light.ambient = Vec3::splat(fill);
        light.studio = Some(Studio {
            intensity: strength,
            rotation: 0.,
        });
        for (offset, width, height, radiance) in panels {
            let inward = -offset.normalize();
            let right = Vec3::Y.cross(inward).normalize();
            let up = inward.cross(right);
            light.areas.push(AreaLight::new(
                center + radius * offset,
                right * (width * radius),
                up * (height * radius),
                radiance,
            ));
        }
        true
    }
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
    fn rigs_surround_the_subject() {
        let mut scene = Scene::default();
        assert!(!Rig::Catalog.apply(&mut scene));
        scene.push(Instance::new(
            crate::geometry::cuboid(Vec3::ONE).unwrap(),
            Material::default(),
        ));
        for rig in [Rig::Softbox, Rig::Strip, Rig::Catalog] {
            assert!(rig.apply(&mut scene));
            assert_eq!(scene.lighting.areas.len(), 3);
            scene.validate().unwrap();
        }
        assert_eq!(ground(&mut scene, Material::default()), Some(2));
        scene.validate().unwrap();
    }
}

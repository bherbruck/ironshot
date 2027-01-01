//! Homogeneous subsurface transport for closed solids.
//!
//! Sample a diffuse launch into the solid and follow independent free
//! flights until the path escapes the same instance. The exit becomes a
//! diffuse vertex for direct light sampling and subsequent scene bounces.

use super::{PreparedScene, Ray, Sample, dielectric::Media};
use crate::Material;
use glam::{Vec2, Vec3};

pub(super) struct Exit {
    pub origin: Vec3,
    pub geometric: Vec3,
    pub normal: Vec3,
    pub gain: Vec3,
    #[cfg(test)]
    pub collisions: usize,
}

pub(super) fn cosine(normal: Vec3, disk: Vec2) -> Vec3 {
    let (x, y) = normal.any_orthonormal_pair();
    let z = (1.0 - disk.length_squared()).max(0.0).sqrt();
    x * disk.x + y * disk.y + normal * z
}

// Convert the artist's diffuse reflectance R to a per-collision pigment
// survival fraction. Kubelka-Munk gives K/S' = (1-R)^2 / (2R).
// With reduced scattering S'=(1-g)S, the desired fraction is S/(S+K).
fn pigment(reflectance: Vec3, g: f32) -> Vec3 {
    let loss = Vec3::ONE - reflectance;
    let twice = reflectance * 2.0;
    twice / (twice + (1.0 - g) * loss * loss)
}

/// Fraction of incident energy routed below the dielectric surface.
/// Keep the local GGX and clearcoat lobes at the original vertex.
pub(super) fn share(material: &Material, cosine: f32) -> f32 {
    let transmit = |ior: f32| {
        let f0 = ((ior - 1.0) / (ior + 1.0)).powi(2);
        (1.0 - f0) * (1.0 - (1.0 - cosine.clamp(0.0, 1.0)).powi(5))
    };
    let coat = 1.0 - material.clearcoat * (1.0 - transmit(material.coat_ior));
    coat * transmit(material.base_ior) * (1.0 - material.metallic) * material.subsurface
}

impl PreparedScene<'_> {
    pub(super) fn walk(
        &self,
        instance: usize,
        start: Vec3,
        geometric: Vec3,
        material: &Material,
        random: Sample,
    ) -> Option<Exit> {
        let mut medium = Media::default();
        medium.enter(material);
        let tint = pigment(material.albedo, material.phase_g);
        let mut gain = Vec3::ONE;
        let mut ray = Ray::new(start, cosine(-geometric, random.disk(32)));
        // Roulette limits work on deep paths. The hard cap also bounds
        // runtimes for optically thick white solids and invalid open meshes.
        for step in 0..128 {
            let dim = 34 + step * 4;
            let flight = medium.free_flight(random, dim);
            if let Some(hit) = self.bvh.boundary(instance, &ray, flight) {
                // Reject inconsistent winding instead of lighting the inside.
                if hit.front_face {
                    return None;
                }
                let p = ray.origin + ray.direction * hit.distance;
                let geometric = -hit.normal;
                // A hole in the exit coating cannot contribute a diffuse
                // exit vertex. Integrate its coverage rather than resampling.
                if self.bvh.has_alpha {
                    gain *= self.scene.instances[instance].coverage(hit.face, hit.weights);
                }
                let smooth = -self.bvh.smooth_normal(self.scene, &hit, -ray.direction);
                let (_, mapped) =
                    self.scene.instances[instance].surface(hit.face, hit.weights, smooth);
                let normal = if mapped.dot(geometric) > 0.0 {
                    mapped
                } else {
                    geometric
                };
                let bias = (p.abs().max_element() + hit.distance).max(1e-3) * 8.0 * f32::EPSILON;
                return Some(Exit {
                    origin: p + geometric * bias,
                    geometric,
                    normal,
                    gain: gain * medium.attenuation(hit.distance),
                    #[cfg(test)]
                    collisions: step,
                });
            }
            if !flight.is_finite() {
                return None;
            }
            // Free flight already accounts for the collision density.
            // Additional absorption varies continuously with distance.
            gain *= tint * medium.attenuation(flight);
            if gain.max_element() <= 0.0 {
                return None;
            }
            if step >= 5 {
                let survive = gain.max_element().clamp(0.05, 0.98);
                if random.draw(dim + 3) >= survive {
                    return None;
                }
                gain /= survive;
            }
            let position = ray.origin + ray.direction * flight;
            let direction = medium.scatter(ray.direction, random.pair(dim + 1));
            ray = Ray::new(position, direction);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Camera, DirectionalLight, Frame, Instance, PathTracer, Projection, Scene, geometry,
    };
    use glam::Mat4;

    fn resin() -> Material {
        Material {
            albedo: Vec3::splat(0.85),
            roughness: 0.5,
            subsurface: 1.0,
            scattering: 6.0,
            absorption: Vec3::new(0.2, 2.0, 6.0),
            phase_g: 0.25,
            ..Default::default()
        }
    }

    fn slab(mat: Material, thickness: f32) -> Scene {
        let mut scene = Scene::default();
        scene.lighting.ambient = Vec3::ZERO;
        scene.lighting.lights = vec![DirectionalLight::new(
            -Vec3::Z,
            Vec3::splat(std::f32::consts::PI),
        )];
        let mesh = geometry::cuboid(Vec3::new(8.0, 8.0, thickness)).unwrap();
        scene.push(Instance::new(mesh, mat));
        scene
    }

    fn probe(scene: &Scene, bounces: u32) -> Vec3 {
        let camera = Camera {
            eye: Vec3::Z * 4.0,
            target: Vec3::ZERO,
            projection: Projection::Orthographic { height: 0.001 },
            ..Default::default()
        };
        let mut frame = Frame::new(1, 1).unwrap();
        frame.enable_linear();
        PathTracer {
            samples: 1024,
            bounces,
            seed: 8,
        }
        .render(scene, &camera, &mut frame);
        assert_eq!(frame.pick(0, 0).unwrap().id, scene.instances[0].id);
        frame.linear().unwrap()[0]
    }

    #[test]
    fn backlight_crosses_opaque_resin_and_falls_with_thickness() {
        let mat = resin();
        let thin = probe(&slab(mat, 0.2), 0);
        let thick = probe(&slab(mat, 1.0), 0);
        assert!(
            thin.x > 0.2 && thin.x > thin.y && thin.y > thin.z,
            "{thin:?}"
        );
        assert!(thick.x < thin.x * 0.5, "{thick:?} vs {thin:?}");
        let local = Material {
            scattering: 0.0,
            ..mat
        };
        assert_eq!(probe(&slab(local, 0.2), 0), Vec3::ZERO);
    }

    #[test]
    fn multiple_collisions_move_the_exit_and_ignore_an_unrelated_inside_part() {
        let mat = Material {
            albedo: Vec3::ONE,
            absorption: Vec3::ZERO,
            ..resin()
        };
        let mut scene = slab(mat, 1.0);
        let interior = geometry::cuboid(Vec3::new(7.0, 7.0, 0.7)).unwrap();
        scene.push(Instance::new(interior, Material::default()));
        let prepared = PathTracer::default().prepare(&scene);
        let start = Vec3::Z * 0.49999;
        let mut scattered = 0;
        for i in 0..256 {
            if let Some(exit) = prepared.walk(0, start, Vec3::Z, &mat, Sample::new(0, 1, i)) {
                assert!(
                    exit.origin.z.abs() >= 0.4999
                        || exit.origin.truncate().abs().max_element() >= 3.999
                );
                if exit.collisions >= 3 && exit.origin.truncate().length() > 0.05 {
                    scattered += 1;
                }
            }
        }
        assert!(scattered > 50, "{scattered} displaced multi-scatter exits");
    }

    #[test]
    fn neutral_medium_preserves_uniform_environment_energy() {
        let mat = Material {
            albedo: Vec3::ONE,
            base_ior: 1.0,
            absorption: Vec3::ZERO,
            ..resin()
        };
        let mut scene = slab(mat, 0.4);
        scene.lighting.ambient = Vec3::ONE;
        scene.lighting.lights.clear();
        let x = probe(&scene, 1);
        assert!(x.abs_diff_eq(Vec3::ONE, 0.055), "{x:?}");
    }

    #[test]
    fn nonuniform_scaling_uses_world_distances() {
        let mat = resin();
        let mut scene = slab(mat, 0.1);
        scene.instances[0].transform = Mat4::from_scale(Vec3::new(1.0, 1.0, 4.0));
        let scaled = probe(&scene, 0);
        let baked = probe(&slab(mat, 0.4), 0);
        assert!(scaled.abs_diff_eq(baked, 0.001), "{scaled:?} vs {baked:?}");
    }

    #[test]
    fn opaque_scattering_parameters_alone_do_not_change_rendering() {
        let plain = Material {
            subsurface: 0.0,
            ..resin()
        };
        let baseline = Material {
            scattering: 0.0,
            absorption: Vec3::ZERO,
            phase_g: 0.0,
            ..plain
        };
        let render = |material| {
            let mut scene = slab(material, 0.2);
            scene.lighting.lights[0].direction = Vec3::Z;
            probe(&scene, 1)
        };
        assert_eq!(render(plain), render(baseline));
    }
}

//! Focused rays for the GPU photon pass. Visibility, dielectric transport
//! and receiver selection all happen after upload.

use super::{Caustics, Emitters, LightSource, Sources};
use crate::{PathTracer, Scene};
use glam::Vec3;
use rayon::prelude::*;
use std::collections::HashMap;

fn row(v: Vec3, tag: u32) -> [u32; 4] {
    [v.x.to_bits(), v.y.to_bits(), v.z.to_bits(), tag]
}

impl PathTracer {
    /// Return the world-space filter radius and three vec4 rows per ray.
    /// The fourth lanes hold the visible object ordinal, punctual light
    /// index (or MAX), and the capture source shifted left one bit. The
    /// low bit marks directional rays for upstream volume shadows.
    /// Punctual flux excludes intensity and spot/range falloff until the
    /// first hit. Zero-flux slots retain the launch index for GPU sampling.
    pub(crate) fn caustic_launches(
        &self,
        scene: &Scene,
        options: Caustics,
    ) -> Option<(f32, Vec<[[u32; 4]; 3]>)> {
        let mesh_lights = Emitters::new(scene);
        let (sources, radius) = Sources::prepare(scene, &mesh_lights, options)?;
        // Triangle.object is compacted in scene order, skipping hidden parts.
        let mut objects = Vec::with_capacity(scene.instances.len());
        let mut emitters = HashMap::new();
        let mut visible = 0;
        for instance in &scene.instances {
            objects.push(visible);
            if instance.visible && instance.material.emission.max_element() > 0. {
                emitters.insert(instance.id, visible);
            }
            visible += u32::from(instance.visible);
        }
        // Match the source table in gpu/trace/capture.rs. Environment
        // and backdrop occupy slots 0 and 1 before all packed lights.
        let lights = &scene.lighting;
        let punctual_base = lights.lights.len() as u32;
        let area_base = punctual_base + lights.punctual.len() as u32;
        let mesh_base = area_base + lights.areas.len() as u32;
        let mut rays = Vec::new();
        rays.try_reserve_exact(options.photons as usize).ok()?;
        (0..options.photons)
            .into_par_iter()
            .with_min_len(256)
            .map(|index| {
                let Some((_, launch)) = sources.launch(self.seed, options.photons, index) else {
                    return [[0; 4], [0, 0, 0, u32::MAX], [0; 4]];
                };
                let (ordinal, light, sun) = match launch.source {
                    LightSource::Punctual(i) => {
                        let index = punctual_base + i as u32;
                        (index, index, 0)
                    }
                    LightSource::Directional(i) => (i as u32, u32::MAX, 1),
                    LightSource::Area(i) => (area_base + i as u32, u32::MAX, 0),
                    LightSource::Mesh(id) => (mesh_base + emitters[&id], u32::MAX, 0),
                    LightSource::Environment | LightSource::Background => unreachable!(),
                };
                [
                    row(launch.ray.origin, objects[launch.target]),
                    row(launch.ray.direction, light),
                    row(launch.flux, ((2 + ordinal) << 1) | sun),
                ]
            })
            .collect_into_vec(&mut rays);
        Some((radius, rays))
    }
}

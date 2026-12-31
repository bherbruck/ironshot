//! Deterministic CPU path tracing for opaque scenes.
//!
//! This subset of Bloodshot's reference renderer supports hard directional
//! shadows, emissive geometry, indirect diffuse and glossy light, thin-lens
//! depth of field and center-ray picking. Use [PathTracer::prepare] once
//! for camera animation over a fixed assembly.

mod bvh;
mod sampling;

use crate::{Camera, Frame, Scene};
use bvh::{Bvh, Hit, Ray};
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use sampling::{Sample, scatter};

/// One pixel stays on a single worker for its entire accumulation.
#[derive(Debug, Clone, Copy)]
pub struct PathTracer {
    /// Paths per pixel. Zero is treated as one.
    pub samples: u32,
    /// Number of indirect scattering events. Zero computes direct lighting
    /// and uses the same ambient approximation as the rasterizer.
    pub bounces: u32,
    /// Change to decorrelate noise across repeated exposures.
    pub seed: u32,
}

impl Default for PathTracer {
    fn default() -> Self {
        Self {
            samples: 8,
            bounces: 2,
            seed: 0,
        }
    }
}

impl PathTracer {
    /// Index a validated scene once. The borrow prevents stale geometry.
    pub fn prepare<'s>(&self, scene: &'s Scene) -> PreparedScene<'s> {
        PreparedScene {
            scene,
            bvh: Bvh::new(scene),
            settings: *self,
        }
    }

    /// Render a validated scene and camera into all frame buffers.
    pub fn render(&mut self, scene: &Scene, camera: &Camera, frame: &mut Frame) {
        self.prepare(scene).render(camera, frame)
    }
}

/// A static scene and reusable world-space bounding volume hierarchy.
pub struct PreparedScene<'s> {
    scene: &'s Scene,
    bvh: Bvh,
    settings: PathTracer,
}

impl PreparedScene<'_> {
    /// Render from a new camera without rebuilding the index. IDs and depths
    /// always refer to the unjittered pinhole ray through the pixel center.
    pub fn render(&self, camera: &Camera, frame: &mut Frame) {
        let width = frame.width;
        let aspect = width as f32 / frame.height as f32;
        let vp = camera.view_projection(aspect);
        let rays = camera.rays(aspect);
        let forward = camera.forward();
        let samples = self.settings.samples.max(1);
        let scale = Vec2::new(2.0 / width as f32, -2.0 / frame.height as f32);
        let pixels = frame
            .rgba
            .par_chunks_exact_mut(4)
            .zip(frame.ids.par_iter_mut())
            .zip(frame.depth.par_iter_mut())
            .zip(frame.faces.par_iter_mut())
            .enumerate();
        let render_pixel =
            |pixel: usize, rgba: &mut [u8], id: &mut u32, depth: &mut f32, face: &mut u32| {
                let corner = Vec2::new((pixel % width) as f32, (pixel / width) as f32) * scale
                    + Vec2::new(-1.0, 1.0);
                let (origin, direction) = rays.ray(corner + scale * 0.5);
                let center = Ray::new(origin, direction);
                let clip = |dir: Vec3| {
                    let f = forward.dot(dir);
                    (camera.near / f, camera.far / f)
                };
                let (near, far) = clip(direction);
                let hit = self.bvh.intersect(&center, near, far, false);
                *face = hit
                    .as_ref()
                    .map_or(0, |h| self.scene.instances[h.instance].mesh.face(h.face));
                (*id, *depth) = match &hit {
                    Some(h) => (
                        self.scene.instances[h.instance].id,
                        vp.project_point3(origin + direction * h.distance)
                            .z
                            .clamp(0.0, 1.0),
                    ),
                    None => (0, f32::INFINITY),
                };
                let linear = if samples == 1 && camera.lens_radius == 0.0 {
                    self.path(center, hit, Sample::new(pixel, self.settings.seed, 0))
                } else {
                    let mut sum = Vec3::ZERO;
                    for i in 0..samples {
                        let sample = Sample::new(pixel, self.settings.seed, i);
                        let jitter = if samples == 1 {
                            Vec2::splat(0.5)
                        } else {
                            Vec2::new(sample.draw(0), sample.draw(1))
                        };
                        let disk = if camera.lens_radius > 0.0 {
                            sample.disk(2)
                        } else {
                            Vec2::ZERO
                        };
                        let (o, d) = rays.pupil(corner + scale * jitter, disk);
                        let ray = Ray::new(o, d);
                        let (near, far) = clip(d);
                        let primary = self.bvh.intersect(&ray, near, far, false);
                        sum += self.path(ray, primary, sample);
                    }
                    sum / samples as f32
                };
                rgba.copy_from_slice(&self.scene.lighting.rgba(linear));
                linear
            };
        if frame.linear.is_empty() {
            pixels.for_each(|(pixel, (((rgba, id), depth), face))| {
                render_pixel(pixel, rgba, id, depth, face);
            });
        } else {
            pixels.zip(frame.linear.par_iter_mut()).for_each(
                |((pixel, (((rgba, id), depth), face)), linear)| {
                    *linear = render_pixel(pixel, rgba, id, depth, face);
                },
            );
        }
    }

    fn path(&self, mut ray: Ray, mut next: Option<Hit>, sample: Sample) -> Vec3 {
        let lighting = &self.scene.lighting;
        let mut weight = Vec3::ONE;
        let mut sum = Vec3::ZERO;
        for depth in 0..=self.settings.bounces {
            let Some(hit) = next else {
                let sky = if depth == 0 {
                    lighting.background
                } else {
                    lighting.environment(ray.direction)
                };
                return sum + weight * sky;
            };
            let mat = &self.scene.instances[hit.instance].material;
            let view = -ray.direction;
            let n = self.bvh.smooth_normal(self.scene, &hit, view);
            let p = ray.origin + hit.distance * ray.direction;
            // Offset along the geometric normal, not the smoothed shading normal.
            let epsilon = (p.abs().max_element() + hit.distance).max(1e-3) * 8.0 * f32::EPSILON;
            let origin = p + hit.normal * epsilon;
            sum += weight * mat.emission;
            for light in &lighting.lights {
                let l = light.direction;
                let cosine = n.dot(l);
                if cosine <= 0.0 || hit.normal.dot(l) <= 0.0 {
                    continue;
                }
                if self
                    .bvh
                    .intersect(&Ray::new(origin, l), 0.0, f32::INFINITY, true)
                    .is_none()
                {
                    sum += weight * mat.brdf(n, view, l) * light.radiance * cosine;
                }
            }
            if depth == self.settings.bounces {
                // Approximate the untraced environment at the last surface.
                sum += weight * lighting.indirect(mat, n, view);
                break;
            }
            let dim = depth as usize * 12 + 8;
            let Some((dir, factor)) = scatter(mat, n, view, sample, dim) else {
                break;
            };
            if dir.dot(hit.normal) <= 0.0 {
                break;
            }
            weight *= factor;
            if depth >= 2 {
                let survival = weight.max_element().clamp(0.05, 0.95);
                if sample.draw(dim + 3) >= survival {
                    break;
                }
                weight /= survival;
            }
            ray = Ray::new(origin, dir);
            next = self.bvh.intersect(&ray, 0.0, f32::INFINITY, false);
        }
        sum
    }
}

#[cfg(test)]
mod tests;

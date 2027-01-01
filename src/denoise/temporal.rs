use super::spatial::Guide;
use crate::{Camera, Frame, Lighting, Scene, camera::CameraRays};
use glam::{Mat4, Vec2, Vec3};
use rayon::prelude::*;
use std::{collections::HashMap, sync::Arc};

fn same_asset<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

// Display exposure and grading do not affect scene-linear history. Comparing
// the immutable HDRI by identity avoids walking its entire texel array.
fn same_lights(a: &Lighting, b: &Lighting) -> bool {
    same_asset(&a.hdri, &b.hdri)
        && a.ambient == b.ambient
        && a.background == b.background
        && a.studio == b.studio
        && a.lights == b.lights
        && a.punctual == b.punctual
        && a.areas == b.areas
}

#[derive(Clone, Copy, Default)]
struct Pixel {
    rgb: Vec3,
    id: u32,
    face: u32,
    guide: Guide,
    count: u8,
}

#[derive(Default)]
pub(super) struct History {
    scene: Scene,
    camera: Camera,
    width: usize,
    pixels: Vec<Pixel>,
    counts: Vec<u8>,
}

impl History {
    pub fn accumulate(
        &mut self,
        frame: &mut Frame,
        scene: &Scene,
        camera: &Camera,
        guides: &[Guide],
        scratch: &mut Vec<Vec3>,
    ) {
        let size = frame.ids.len();
        let compatible = self.width == frame.width
            && self.pixels.len() == size
            && same_lights(&self.scene.lighting, &scene.lighting);
        self.counts.resize(size, 1);
        if compatible {
            let motion = Motion::new(frame, camera, &self.camera, scene, &self.scene);
            scratch
                .par_iter_mut()
                .zip(self.counts.par_iter_mut())
                .enumerate()
                .for_each(|(i, (out, count))| {
                    let current = frame.linear[i];
                    let Some((history, age)) = motion.sample(i, frame, guides[i], &self.pixels)
                    else {
                        *out = current;
                        *count = 1;
                        return;
                    };
                    let prior = if motion.stationary {
                        *count = (age + 1).min(32);
                        history
                    } else {
                        *count = (age + 1).min(8);
                        neighborhood_clamp(i, history, frame, guides)
                    };
                    *out = prior.lerp(current, 1. / f32::from(*count));
                    if !out.is_finite() {
                        *out = current;
                        *count = 1;
                    }
                });
            std::mem::swap(&mut frame.linear, scratch);
        } else {
            self.counts.fill(1);
            self.pixels.resize(size, Pixel::default());
        }
        self.pixels
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, pixel)| {
                *pixel = Pixel {
                    rgb: frame.linear[i],
                    id: frame.ids[i],
                    face: frame.faces[i],
                    guide: guides[i],
                    count: self.counts[i],
                };
            });
        self.width = frame.width;
        self.camera = *camera;
        self.scene.clone_from(scene);
    }
}

struct Motion {
    stationary: bool,
    transforms: HashMap<u32, Mat4>,
    rays: CameraRays,
    forward: Vec3,
    previous: CameraRays,
    old_camera: Camera,
    extent: Vec2,
}

impl Motion {
    fn new(
        frame: &Frame,
        camera: &Camera,
        old_camera: &Camera,
        scene: &Scene,
        previous: &Scene,
    ) -> Self {
        let old: HashMap<_, _> = previous
            .instances
            .iter()
            .filter(|part| part.visible)
            .map(|part| (part.id, part))
            .collect();
        let mut transforms = HashMap::with_capacity(old.len());
        let mut stationary = camera == old_camera;
        for current in scene.instances.iter().filter(|part| part.visible) {
            let Some(prior) = old.get(&current.id).filter(|prior| {
                Arc::ptr_eq(&prior.mesh, &current.mesh)
                    && same_asset(&prior.textures, &current.textures)
                    && prior.material == current.material
            }) else {
                stationary = false;
                continue;
            };
            let motion = if prior.transform == current.transform {
                Mat4::IDENTITY
            } else {
                stationary = false;
                // World now -> object local -> world at the previous sample.
                prior.transform * current.transform.inverse()
            };
            transforms.insert(current.id, motion);
        }
        Self {
            stationary: stationary && old.len() == transforms.len(),
            transforms,
            rays: camera.rays(frame.aspect()),
            forward: camera.forward(),
            previous: old_camera.rays(frame.aspect()),
            old_camera: *old_camera,
            extent: Vec2::new(frame.width as f32, frame.height as f32),
        }
    }

    fn sample(
        &self,
        i: usize,
        frame: &Frame,
        guide: Guide,
        pixels: &[Pixel],
    ) -> Option<(Vec3, u8)> {
        let id = frame.ids[i];
        if id == 0 {
            return None;
        }
        let transform = self.transforms.get(&id)?;
        let matches = |p: &Pixel| p.id == id && p.face == frame.faces[i];
        if self.stationary {
            let p = &pixels[i];
            return (matches(p) && (p.guide.depth - guide.depth).abs() <= guide.tolerance)
                .then_some((p.rgb, p.count));
        }
        let center =
            Vec2::new((i % frame.width) as f32, (i / frame.width) as f32) + Vec2::splat(0.5);
        let ndc = (center / self.extent - Vec2::splat(0.5)) * Vec2::new(2., -2.);
        let (origin, direction) = self.rays.ray(ndc);
        let world = origin + direction * (guide.depth / self.forward.dot(direction));
        let projected = self.previous.project(transform.transform_point3(world))?;
        if !projected.in_frame()
            || projected.depth < self.old_camera.near
            || projected.depth > self.old_camera.far
        {
            return None;
        }

        // Reject each bilinear tap independently before normalizing. A new
        // foreground surface must not borrow color from the old occluder.
        let xy = projected.uv * self.extent - Vec2::splat(0.5);
        let base = xy.floor().as_ivec2();
        let mut rgb = Vec3::ZERO;
        let mut total = 0.;
        let mut age = 0.;
        for y in [base.y, base.y + 1] {
            for x in [base.x, base.x + 1] {
                if x < 0 || y < 0 || x as usize >= frame.width || y as usize >= frame.height {
                    continue;
                }
                let p = &pixels[y as usize * frame.width + x as usize];
                if !matches(p) {
                    continue;
                }
                let d = xy - Vec2::new(x as f32, y as f32);
                let error = (p.guide.predict(d) - projected.depth).abs();
                if error > p.guide.tolerance {
                    continue;
                }
                let weight = (1. - d.x.abs()) * (1. - d.y.abs());
                rgb += weight * p.rgb;
                age += weight * f32::from(p.count);
                total += weight;
            }
        }
        if total < 0.15 {
            return None;
        }
        Some((rgb / total, (age / total).round() as u8))
    }
}

// Cap stale lighting and view-dependent highlights using only neighbors
// that belong to the same continuous surface in the current image.
fn neighborhood_clamp(i: usize, history: Vec3, frame: &Frame, guides: &[Guide]) -> Vec3 {
    let w = frame.width;
    let (x, y) = (i % w, i / w);
    let mut min = frame.linear[i];
    let mut max = min;
    for row in y.saturating_sub(1)..=(y + 1).min(frame.height - 1) {
        for col in x.saturating_sub(1)..=(x + 1).min(w - 1) {
            let j = row * w + col;
            if frame.ids[j] != frame.ids[i] {
                continue;
            }
            let delta = Vec2::new(col as f32 - x as f32, row as f32 - y as f32);
            if guides[i].error(guides[j], delta) > 3.0 {
                continue;
            }
            min = min.min(frame.linear[j]);
            max = max.max(frame.linear[j]);
        }
    }
    history.clamp(min, max)
}

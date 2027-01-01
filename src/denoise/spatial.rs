use crate::{Camera, Frame, Projection};
use glam::{Vec2, Vec3};
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Guide {
    pub depth: f32,
    pub slope: Vec2,
    pub tolerance: f32,
    transmission: f32,
    relief: bool,
}

impl Guide {
    /// Predicted axial depth at a nearby pixel offset.
    pub fn predict(self, delta: Vec2) -> f32 {
        self.depth + self.slope.dot(delta)
    }

    /// Compare each center to the local plane at the other. This lets a
    /// sloping surface share samples while preserving a crease or depth step.
    pub fn error(self, other: Self, delta: Vec2) -> f32 {
        let a = (self.predict(delta) - other.depth).abs();
        let b = (other.predict(-delta) - self.depth).abs();
        a.max(b) / self.tolerance.max(other.tolerance)
    }
}

pub(super) fn guides(frame: &Frame, camera: &Camera, scene: &crate::Scene, output: &mut [Guide]) {
    let surfaces: std::collections::HashMap<_, _> = scene
        .instances
        .iter()
        .filter_map(|part| {
            let t = part.material.transmission;
            let relief = part
                .textures
                .as_ref()
                .is_some_and(|maps| maps.normal.is_some());
            (t > 0. || relief).then_some((part.id, (t, relief)))
        })
        .collect();
    let w = frame.width;
    let h = frame.height;
    let near = camera.near;
    let far = camera.far;
    let depth = |i: usize| {
        let z = frame.depth[i];
        if camera.is_orthographic() {
            near + z * (far - near)
        } else {
            near / (1.0 - z + z * (near / far))
        }
    };
    output.par_iter_mut().enumerate().for_each(|(i, guide)| {
        let id = frame.ids[i];
        if id == 0 {
            *guide = Guide::default();
            return;
        }
        let z = depth(i);
        let (pitch, quantization) = match camera.projection {
            Projection::Orthographic { height } => (height / h as f32, far * f32::EPSILON),
            Projection::Perspective { fov_y } => (
                2. * (fov_y * 0.5).tan() * z / h as f32,
                z * (z / near) * f32::EPSILON,
            ),
        };
        // Estimate each depth derivative from the closer same-part
        // neighbor. A silhouette must not turn a depth jump into a slope.
        let slope = |position: usize, size: usize, stride: usize| {
            let left = (position > 0 && frame.ids[i - stride] == id).then(|| z - depth(i - stride));
            let right =
                (position + 1 < size && frame.ids[i + stride] == id).then(|| depth(i + stride) - z);
            match (left, right) {
                (Some(l), Some(r)) => {
                    if l.abs() < r.abs() {
                        l
                    } else {
                        r
                    }
                }
                (Some(d), None) | (None, Some(d)) if d.abs() <= pitch * 3.0 => d,
                _ => 0.,
            }
        };
        let (transmission, relief) = surfaces.get(&id).copied().unwrap_or_default();
        *guide = Guide {
            depth: z,
            transmission,
            relief,
            slope: Vec2::new(slope(i % w, w, 1), slope(i / w, h, w)),
            tolerance: (pitch * 0.35)
                .min(z * 0.01)
                .max(quantization * 2.)
                .max(f32::MIN_POSITIVE),
        }
    });
}

/// Separable tent coefficients evaluated jointly because the range weights
/// depend on each 2D pair. Dilation creates the holes in the à trous kernel.
pub(super) fn filter(frame: &mut Frame, guides: &[Guide], scratch: &mut Vec<Vec3>, pass: u8) {
    let w = frame.width;
    let h = frame.height;
    let step = 1usize << pass;
    let sigma = 0.5 / (1. + 0.35 * f32::from(pass));
    let step_scale = (step as f32).sqrt();
    scratch.par_iter_mut().enumerate().for_each(|(i, out)| {
        let id = frame.ids[i];
        let center = frame.linear[i];
        // Wider kernels erase intentional fine relief on normal-mapped
        // surfaces. Keep the first 3x3 pass and skip the dilated passes.
        if id == 0 || (pass > 0 && guides[i].relief && guides[i].transmission == 0.) {
            *out = center;
            return;
        }
        let x = i % w;
        let y = i / w;
        // Refracted paths frequently contain a few bright samples and many
        // dark ones. A narrow bilateral range would preserve both as edges.
        // Widen it on the first passes only, retaining the geometric tests.
        let sigma = sigma * (1. + guides[i].transmission * (3.0 / (1. + 2. * pass as f32)));
        let mut sum = center;
        let mut total = 1.0;
        for dy in -1isize..=1 {
            let ny = y.wrapping_add_signed(dy * step as isize);
            if ny >= h {
                continue;
            }
            for dx in -1isize..=1 {
                let nx = x.wrapping_add_signed(dx * step as isize);
                if nx >= w || (dx == 0 && dy == 0) {
                    continue;
                }
                let j = ny * w + nx;
                if frame.ids[j] != id {
                    continue;
                }
                let offset = Vec2::new(dx as f32, dy as f32) * step as f32;
                let dz = guides[i].error(guides[j], offset) / step_scale;
                if dz > 3.0 {
                    continue;
                }

                let neighbor = frame.linear[j];
                // Normalize by local radiance to keep highlights in HDR.
                // A small floor permits filtering even in deep shadows.
                let scale = 0.02
                    + sigma
                        * (center.abs().max_element() * 0.5 + neighbor.abs().max_element() * 0.5);
                let difference = (neighbor - center) / scale;
                let tent = if dx == 0 || dy == 0 { 0.5 } else { 0.25 };
                let weight = tent / (1.0 + difference.length_squared() / 3.0 + dz * dz).powi(2);
                sum += neighbor * weight;
                total += weight;
            }
        }
        let value = sum / total;
        *out = if value.is_finite() { value } else { center };
    });
    std::mem::swap(&mut frame.linear, scratch);
}

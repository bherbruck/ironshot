use std::f32::consts::TAU;

use glam::{Vec2, Vec3, Vec4};
use rayon::prelude::*;

use super::{Grid, SmokeError, Solver};
use crate::{Camera, Frame, Lighting};

/// Isotropic single scattering with Beer-Lambert extinction. Heat produces
/// an orange to white glow. Set `emission` to zero for smoke or steam.
#[derive(Clone, Copy, Debug)]
pub struct Volume {
    /// Extinction per world unit at unit density.
    pub extinction: f32,
    pub albedo: Vec3,
    /// Radiance scale at unit heat.
    pub emission: f32,
    /// Camera ray samples per voxel. One to eight.
    pub samples_per_cell: u8,
}

impl Default for Volume {
    fn default() -> Self {
        Self {
            extinction: 6.0,
            albedo: Vec3::splat(0.72),
            emission: 12.0,
            samples_per_cell: 2,
        }
    }
}

impl Volume {
    fn valid(self) -> bool {
        (1..=8).contains(&self.samples_per_cell)
            && self.albedo.is_finite()
            && self.albedo.min_element() >= 0.0
            && self.albedo.max_element() <= 1.0
            && [self.extinction, self.emission]
                .into_iter()
                .all(|v| v.is_finite() && v >= 0.0)
    }
}

impl Solver<'_> {
    /// Add the current plume to an existing straight-alpha frame. The first
    /// opaque scene depth clips each ray. Depth and picking IDs are preserved.
    /// Renders in scene-linear RGB and updates display RGBA with the given grade.
    pub fn composite(
        &self,
        frame: &mut Frame,
        camera: &Camera,
        lighting: &Lighting,
        volume: Volume,
    ) -> Result<(), SmokeError> {
        if frame.linear.is_empty() {
            return Err(SmokeError::MissingLinear);
        }
        if !camera.is_valid() || !volume.valid() || !lighting.is_valid() {
            return Err(SmokeError::Render);
        }
        let shaded = self.shade(lighting, volume);
        let rays = camera.rays(frame.aspect());
        let forward = camera.forward();
        let width = frame.width;
        let scale = Vec2::new(2.0 / width as f32, -2.0 / frame.height as f32);
        let grid = self.grid;
        let step = grid.cell / f32::from(volume.samples_per_cell);
        let last = grid.local(grid.max) - Vec3::splat(0.5);
        (
            frame.rgba.par_chunks_mut(4),
            frame.linear.par_iter_mut(),
            frame.depth.par_iter(),
        )
            .into_par_iter()
            .enumerate()
            .for_each(|(i, (rgba, rgb, &depth))| {
                let ndc = (Vec2::new((i % width) as f32, (i / width) as f32) + Vec2::splat(0.5))
                    * scale
                    + Vec2::new(-1.0, 1.0);
                let (origin, dir) = rays.ray(ndc);
                let cosine = forward.dot(dir);
                let z = depth.clamp(0.0, 1.0);
                let far = if camera.is_orthographic() {
                    camera.near + z * (camera.far - camera.near)
                } else {
                    camera.near / (1.0 - z + z * camera.near / camera.far)
                };
                let Some((start, end)) = grid.clip(origin, dir, camera.near / cosine, far / cosine)
                else {
                    return;
                };
                let count = ((end - start) / step).ceil().max(1.0) as u32;
                let dt = (end - start) / count as f32;
                let first = grid.local(origin + dir * (start + 0.5 * dt));
                let increment = dir * (dt / grid.cell);
                let mut through = 1.0;
                let mut glow = Vec3::ZERO;
                for k in 0..count {
                    // Extend boundary samples to their outer faces. The zero
                    // ghost cells are a flow boundary, not missing optical depth.
                    let point = (first + increment * k as f32).clamp(Vec3::ONE, last);
                    if self.walls.contains(grid, point) {
                        continue;
                    }
                    let cell = grid.sample(&shaded, point);
                    if cell.w <= 0.0 {
                        continue;
                    }
                    let alpha = -(-cell.w * dt).exp_m1();
                    glow += cell.truncate() * (through * alpha / cell.w);
                    through *= 1.0 - alpha;
                    if through < 1e-4 {
                        break;
                    }
                }
                if through == 1.0 {
                    return;
                }
                let background_alpha = through * f32::from(rgba[3]) / 255.0;
                let alpha = (1.0 - through) + background_alpha;
                *rgb = (glow + *rgb * background_alpha) / alpha;
                rgba.copy_from_slice(&lighting.rgba(*rgb));
                rgba[3] = (alpha * 255.0).round() as u8;
            });
        Ok(())
    }

    /// Cache the isotropic source term per voxel, including smoke shadowing
    /// along each directional light. Finite cards contribute a center sample.
    fn shade(&self, lighting: &Lighting, volume: Volume) -> Vec<Vec4> {
        let grid = self.grid;
        let mut field = vec![Vec4::ZERO; grid.len];
        let ambient = lighting.ambient + lighting.hdri.as_ref().map_or(Vec3::ZERO, |h| h.mean());
        let reach = grid.limit.length();
        grid.each(|i, p| {
            let density = self.medium[i].x;
            let smoke = volume.extinction * density;
            // A hot reaction zone can glow even when the soot yield is zero.
            let flame = self.reaction[i] * 0.45;
            let sigma = smoke + flame;
            if sigma <= 1e-6 {
                return;
            }
            let mut incident = ambient;
            for light in &lighting.lights {
                let end = p + light.direction * reach;
                if self.walls.clip(grid, p, end) != end {
                    continue;
                }
                let mut optical_depth = 0.0;
                let mut q = p + light.direction * 0.75;
                while q.cmpge(Vec3::splat(0.5)).all() && q.cmple(grid.local(grid.max)).all() {
                    optical_depth += grid.sample(&self.medium, q).x;
                    q += light.direction * 1.5;
                }
                let visibility = (-optical_depth * volume.extinction * grid.cell * 1.5).exp();
                incident += light.radiance * (visibility / (2.0 * TAU));
            }
            let world = grid.min + (p - Vec3::splat(0.5)) * grid.cell;
            for area in &lighting.areas {
                if let Some((direction, distance, radiance, pdf)) =
                    area.sample_towards(world, Vec2::splat(0.5))
                {
                    let end = p + direction * (distance / grid.cell).min(reach);
                    if self.walls.clip(grid, p, end) != end {
                        continue;
                    }
                    incident += radiance * (1.0 / (pdf * 2.0 * TAU)).min(0.5);
                }
            }
            let heat = self.medium[i].y;
            let tint = Vec3::new(1.0, heat * 0.57, heat * heat * 0.22);
            let source = incident * volume.albedo + tint * (heat * heat * volume.emission);
            let blue = Vec3::new(0.10, 0.38, 1.0);
            let core = blue.lerp(tint, density.clamp(0.0, 1.0)) * (volume.emission * heat);
            field[i] = (source * smoke + core * flame).extend(sigma);
        });
        field
    }
}

impl Grid {
    fn clip(self, origin: Vec3, direction: Vec3, mut lo: f32, mut hi: f32) -> Option<(f32, f32)> {
        for axis in 0..3 {
            let d = direction[axis];
            if d == 0.0 {
                if !(self.min[axis]..=self.max[axis]).contains(&origin[axis]) {
                    return None;
                }
            } else {
                let a = (self.min[axis] - origin[axis]) / d;
                let b = (self.max[axis] - origin[axis]) / d;
                lo = lo.max(a.min(b));
                hi = hi.min(a.max(b));
            }
        }
        (lo < hi).then_some((lo, hi))
    }
}

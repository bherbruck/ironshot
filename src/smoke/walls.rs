//! Center-sampled static obstacles, shared by flow, pressure and shading.

use super::{Grid, Plume, SmokeError};
use glam::{Vec3, Vec4};

pub(super) struct Walls {
    pub solid: Vec<bool>,
    pub open: Vec<u8>,
    active: bool,
}

impl Walls {
    pub fn new(grid: Grid, config: &Plume) -> Result<Self, SmokeError> {
        let mut solid = vec![false; grid.len];
        let mut open = vec![6; grid.len];
        let mut bad = false;
        let mut active = false;
        if !config.obstacles.is_empty() {
            grid.each(|i, p| {
                let point = grid.min + (p - Vec3::splat(0.5)) * grid.cell;
                for obstacle in &config.obstacles {
                    let d = obstacle.distance(point);
                    if !d.is_finite() {
                        bad = true;
                    }
                    if d <= 0.0 {
                        solid[i] = true;
                        active = true;
                    }
                }
            });
            if bad {
                return Err(SmokeError::Settings);
            }
            let [x, y, z] = grid.strides;
            grid.each(|i, _| {
                open[i] = [i - x, i + x, i - y, i + y, i - z, i + z]
                    .into_iter()
                    .filter(|&j| !solid[j])
                    .count() as u8;
            });
        }
        Ok(Self {
            solid,
            open,
            active,
        })
    }

    #[inline]
    pub fn contains(&self, g: Grid, p: Vec3) -> bool {
        if !self.active {
            return false;
        }
        let cell = p.round().as_ivec3();
        if cell.min_element() < 1 || !cell.as_vec3().cmplt(g.limit).all() {
            return false;
        }
        self.solid
            [cell.x as usize + g.strides[1] * cell.y as usize + g.strides[2] * cell.z as usize]
    }

    /// Renormalize the trilinear stencil at cut cells. Otherwise a solid's
    /// zero-valued fields would dilute fuel and act as a supply of fresh air.
    pub fn sample_gas(&self, grid: Grid, data: &[Vec4], p: Vec3) -> Vec4 {
        if !self.active {
            return grid.sample(data, p);
        }
        if !p.cmpge(Vec3::ZERO).all() || !p.cmplt(grid.limit).all() {
            return Vec4::ZERO;
        }
        let [x, y, z] = p.as_uvec3().to_array().map(|i| i as usize);
        let [_, row, plane] = grid.strides;
        let base = x + y * row + z * plane;
        let f = p - p.floor();
        let mut sum = Vec4::ZERO;
        let mut coverage = 0.0;
        for (k, wz) in [(0, 1.0 - f.z), (plane, f.z)] {
            for (j, wy) in [(0, 1.0 - f.y), (row, f.y)] {
                for (i, wx) in [(0, 1.0 - f.x), (1, f.x)] {
                    let index = base + i + j + k;
                    if !self.solid[index] {
                        let weight = wx * wy * wz;
                        sum += data[index] * weight;
                        coverage += weight;
                    }
                }
            }
        }
        if coverage > 0.0 {
            sum / coverage
        } else {
            Vec4::ZERO
        }
    }

    /// Traverse crossed voxel faces from an interior cell center. Tracing to
    /// the first blocked face prevents tunneling over thin walls at high speed.
    #[inline]
    pub fn clip(&self, grid: Grid, center: Vec3, end: Vec3) -> Vec3 {
        let delta = end - center;
        if !self.active || delta.abs().max_element() < 0.5 {
            return end;
        }
        if !delta.is_finite() {
            return center;
        }
        let stride = delta.abs().recip();
        let mut crossing = stride * 0.5;
        let step = delta.signum();
        let mut cell = center;
        loop {
            let axis = crossing.min_position();
            let t = crossing[axis];
            if t >= 1.0 {
                return end;
            }
            cell[axis] += step[axis];
            if cell[axis] < 1.0 || cell[axis] >= grid.limit[axis] {
                return end;
            }
            if self.contains(grid, cell) {
                // Stay just on the fluid side for the interpolation stencil.
                return center + delta * (t * (1.0 - 1e-5));
            }
            crossing[axis] += stride[axis];
        }
    }

    pub fn seal(&self, grid: Grid, velocity: &mut [Vec3], wind: Vec3) {
        if !self.active {
            return;
        }
        grid.each(|i, p| {
            for (axis, s) in grid.strides.into_iter().enumerate() {
                // Each component is the flow on a positive face. Cancel
                // ambient wind as well as the simulated velocity perturbation.
                if self.solid[i] || self.solid[i + s] {
                    velocity[i][axis] = -wind[axis];
                }
                if self.solid[i] && p[axis] == 1.0 {
                    velocity[i - s][axis] = -wind[axis];
                }
            }
        });
    }
}

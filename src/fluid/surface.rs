//! Compact density splats on a world-aligned lattice. Only grid points
//! inside a marker's kernel support are visited when accumulating density.

use super::{FluidError, Solver};
use crate::{
    Mesh,
    geometry::sdf::{Grid, Sdf},
};
use glam::{UVec3, Vec3};

impl Solver<'_> {
    /// Reconstruct a closed, smooth-shaded liquid mesh. Returns `None` before
    /// the first drop. Half the particle spacing is a good preview voxel size.
    /// The occupied box must fit the cell and triangle budgets of [Grid].
    pub fn mesh(&self, voxel: f32) -> Result<Option<Mesh>, FluidError> {
        self.reconstruct(voxel, false)
    }

    /// Adjust the global isosurface level to match [Self::marker_volume].
    /// Bisection measures the enclosed volume on the same tetrahedra used
    /// for extraction, including obstacle and tank clipping. Fully crowded
    /// tanks may not have room for the requested volume. A global fit may
    /// also suppress isolated drops below the selected density threshold.
    pub fn volume_mesh(&self, voxel: f32) -> Result<Option<Mesh>, FluidError> {
        self.reconstruct(voxel, true)
    }

    fn reconstruct(&self, voxel: f32, fit: bool) -> Result<Option<Mesh>, FluidError> {
        if !voxel.is_finite() || voxel <= 0.0 || voxel > self.liquid.spacing * 0.5 {
            return Err(FluidError::Voxel);
        }
        let Some(first) = self.particles.first() else {
            return Ok(None);
        };
        let mut min = first.position;
        let mut max = min;
        for p in &self.particles {
            min = min.min(p.position);
            max = max.max(p.position);
        }
        let support = self.liquid.spacing * 1.45;
        let padding = Vec3::splat(support + voxel);
        let origin = ((min - padding) / voxel).floor() * voxel;
        let cells = ((max + padding - origin) / voxel).ceil().as_uvec3();
        let [nx, ny, nz] = cells.to_array().map(|n| n as usize);
        if nx.min(ny).min(nz) < 2 || nx.saturating_mul(ny).saturating_mul(nz) > 1 << 22 {
            return Err(FluidError::Surface(
                crate::geometry::GeometryError::Invalid(
                    "liquid surface exceeds the grid budget, enlarge voxels or reduce the simulated region",
                ),
            ));
        }
        let grid = Grid::new(origin, origin + cells.as_vec3() * voxel, cells.to_array());
        let row = nx + 1;
        let slice = row * (ny + 1);
        let mut values = vec![0.63f32; slice * (nz + 1)];
        let extent = Vec3::splat(support / voxel);
        let inv_radius_squared = (voxel / support).powi(2);
        for marker in &self.particles {
            let center = (marker.position - origin) / voxel;
            let [x0, y0, z0] = (center - extent).ceil().as_uvec3().min(cells).to_array();
            let [x1, y1, z1] = (center + extent).floor().as_uvec3().min(cells).to_array();
            for z in z0..=z1 {
                let dz2 = (z as f32 - center.z).powi(2);
                for y in y0..=y1 {
                    let yz2 = (y as f32 - center.y).powi(2) + dz2;
                    let offset = z as usize * slice + y as usize * row;
                    for x in x0..=x1 {
                        let r2 = (x as f32 - center.x).powi(2) + yz2;
                        let w = (1.0 - r2 * inv_radius_squared).max(0.0);
                        values[offset + x as usize] -= w * w * w;
                    }
                }
            }
        }
        let inside_min = self.liquid.min;
        let inside_max = self.liquid.max;
        let obstacles = self.liquid.obstacles.clone();
        if fit {
            super::volume::fit(self, grid, &mut values)?;
        }
        let field = Sdf::new(move |p| {
            let UVec3 { x, y, z } = ((p - origin) / voxel).round().as_uvec3().min(cells);
            let density = values[z as usize * slice + y as usize * row + x as usize];
            // Restrict the surface to the vessel and exclude the product.
            if fit || density >= 0.63 {
                return density;
            }
            let mut exclusion = (inside_min - p).max(p - inside_max).max_element();
            for obstacle in &obstacles {
                exclusion = exclusion.max(-obstacle.distance(p));
            }
            density.max(exclusion / voxel)
        });
        Ok(Some(field.mesh(grid)?))
    }
}

//! Piecewise-constant axis-aligned media. Distances are in world units.
//! Geometry never has to enclose a grid. The integrator walks the union
//! of voxel boundaries and adds all overlapping local coefficients.

mod march;
pub(super) use march::Flight;
mod phase;
#[cfg(test)]
mod tests;

use super::{PreparedScene, bvh::Ray};
use glam::{DVec3, Vec3};
pub use phase::Phase;
use std::sync::Arc;

/// Local density multiplies the medium's absorption and scattering.
/// Emission is independent RGB radiance per world unit. Multiply it by
/// density in your field function for a source that follows the gas.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Voxel {
    pub density: f32,
    pub emission: Vec3,
}

impl From<f32> for Voxel {
    fn from(density: f32) -> Self {
        Self {
            density,
            emission: Vec3::ZERO,
        }
    }
}

/// Coefficients per unit density per world unit. The extinction of a
/// channel is the sum of its absorption and the scalar scattering rate.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VolumeMedium {
    pub absorption: Vec3,
    pub scattering: f32,
    pub phase: Phase,
}

#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum VolumeError {
    #[error("expected a finite nonempty volume box and 1..=16777216 cells")]
    Domain,
    #[error("voxel count does not match the grid dimensions")]
    Count,
    #[error("invalid volume coefficients or scattering phase")]
    Medium,
    #[error("density and emission must be finite and nonnegative at voxel {0}")]
    Voxel(usize),
}

#[derive(Clone, Debug)]
struct Domain {
    lower: DVec3,
    upper: DVec3,
    spacing: DVec3,
    size: [usize; 3],
    count: usize,
}

fn nonnegative(v: Vec3) -> bool {
    v.is_finite() && v.min_element() >= 0.
}

impl Domain {
    fn new(
        min: Vec3,
        max: Vec3,
        cells: [u32; 3],
        medium: VolumeMedium,
    ) -> Result<Self, VolumeError> {
        if !nonnegative(medium.absorption)
            || !(0.0..=f32::MAX).contains(&medium.scattering)
            || !medium.phase.is_valid()
        {
            return Err(VolumeError::Medium);
        }
        let size = cells.map(|v| v as usize);
        let count = size
            .into_iter()
            .try_fold(1usize, usize::checked_mul)
            .ok_or(VolumeError::Domain)?;
        if !min.is_finite()
            || !max.is_finite()
            || !max.cmpgt(min).all()
            || !(1..=1 << 24).contains(&count)
        {
            return Err(VolumeError::Domain);
        }
        let lower = min.as_dvec3();
        let upper = max.as_dvec3();
        let spacing = (upper - lower) / DVec3::from_array(cells.map(f64::from));
        Ok(Self {
            lower,
            upper,
            spacing,
            size,
            count,
        })
    }

    fn center(&self, i: usize) -> Vec3 {
        let [x, y, _] = self.size;
        let cell = [i % x, (i / x) % y, i / (x * y)];
        (self.lower + self.spacing * DVec3::from_array(cell.map(|v| v as f64 + 0.5))).as_vec3()
    }
}

/// Immutable grid snapshot. Clones share voxel storage. The lower faces
/// are inclusive and the upper faces exclusive on rays parallel to a face.
#[derive(Clone, Debug)]
pub struct VolumeGrid {
    domain: Domain,
    medium: VolumeMedium,
    voxels: Arc<[Voxel]>,
}

impl VolumeGrid {
    /// Outer corners of the grid in world space.
    #[must_use]
    pub fn bounds(&self) -> (Vec3, Vec3) {
        (self.domain.lower.as_vec3(), self.domain.upper.as_vec3())
    }

    /// Cell counts along the world x, y and z axes.
    #[must_use]
    pub fn dimensions(&self) -> [u32; 3] {
        self.domain.size.map(|n| n as u32)
    }

    /// Uniform coefficients applied to this grid's density field.
    #[must_use]
    pub fn medium(&self) -> VolumeMedium {
        self.medium
    }

    /// Voxel samples in the order accepted by [Self::new].
    #[must_use]
    pub fn voxels(&self) -> &[Voxel] {
        &self.voxels
    }

    /// Supply one voxel per cell, x changing fastest, then y, then z.
    /// The two corners specify outer bounds, independent of resolution.
    pub fn new(
        min: Vec3,
        max: Vec3,
        cells: [u32; 3],
        medium: VolumeMedium,
        voxels: Vec<Voxel>,
    ) -> Result<Self, VolumeError> {
        let domain = Domain::new(min, max, cells, medium)?;
        Self::assemble(domain, medium, voxels)
    }

    /// Sample an analytic field or a solver once per voxel centre.
    /// The callback can return a scalar density or a complete [Voxel].
    ///
    /// ```
    /// use ironshot::{glam::Vec3, trace::{VolumeGrid,VolumeMedium}};
    /// let gas = VolumeGrid::from_fn(
    ///     Vec3::ZERO, Vec3::ONE, [24,24,24],
    ///     VolumeMedium { scattering: 0.75, ..Default::default() },
    ///     |p| (1.0-p.y).powi(2),
    /// )?;
    /// # Ok::<(), ironshot::trace::VolumeError>(())
    /// ```
    pub fn from_fn<V: Into<Voxel>>(
        min: Vec3,
        max: Vec3,
        cells: [u32; 3],
        medium: VolumeMedium,
        mut field: impl FnMut(Vec3) -> V,
    ) -> Result<Self, VolumeError> {
        let domain = Domain::new(min, max, cells, medium)?;
        let voxels = (0..domain.count)
            .map(|i| field(domain.center(i)).into())
            .collect();
        Self::assemble(domain, medium, voxels)
    }

    fn assemble(
        domain: Domain,
        medium: VolumeMedium,
        voxels: Vec<Voxel>,
    ) -> Result<Self, VolumeError> {
        if voxels.len() != domain.count {
            return Err(VolumeError::Count);
        }
        for (i, v) in voxels.iter().enumerate() {
            if !(0.0..=f32::MAX).contains(&v.density) || !nonnegative(v.emission) {
                return Err(VolumeError::Voxel(i));
            }
        }
        Ok(Self {
            domain,
            medium,
            voxels: voxels.into(),
        })
    }

    /// Exact unscattered Beer–Lambert transmittance between two points.
    #[must_use]
    pub fn transmittance(&self, start: Vec3, end: Vec3) -> Vec3 {
        let delta = end - start;
        let Some(dir) = delta.try_normalize() else {
            return Vec3::ONE;
        };
        let ray = Ray::new(start, dir);
        (-self.optical_depth(&ray, 0., delta.length(), true))
            .exp()
            .as_vec3()
    }
}

impl PreparedScene<'_> {
    /// Attach one immutable volume snapshot. Call once per grid. Grids
    /// may overlap, use different resolutions or contain the camera.
    /// No bounding surface or mesh instance is required. Attach all
    /// grids before building a caustic map to avoid repeated rebuilds.
    #[must_use]
    pub fn with_volume(mut self, grid: VolumeGrid) -> Self {
        self.volumes.push(grid);
        if let Some(map) = self.caustics.take() {
            return self.with_caustics(map.options);
        }
        self
    }
}

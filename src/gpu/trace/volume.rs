//! Dense immutable grid snapshots share the texture atlas. WebGPU's eight
//! storage slots are already in use by the portable BVH pipeline.
use super::{GpuError, GpuPathTracer, atlas::Atlas};
use crate::trace::{Phase, VolumeGrid};
use glam::Vec3;

pub(super) type Grids = Vec<VolumeGrid>;
const MAX_GRIDS: usize = 8;
const DESCRIPTOR: usize = 16;

pub(super) fn same(a: &[VolumeGrid], b: &[VolumeGrid]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            // Immutable snapshots share voxels when cloned.
            std::ptr::eq(a.voxels(), b.voxels())
                && a.bounds() == b.bounds()
                && a.dimensions() == b.dimensions()
                && a.medium() == b.medium()
        })
}

impl GpuPathTracer {
    /// Replace all participating grids. The tracer retains the immutable
    /// snapshots across animation frames. Pass an empty slice to clear.
    ///
    /// Supports eight overlapping grids and at most 16,384 summed axis
    /// lengths. Grids and material textures share the device's storage
    /// buffer limit, checked when the scene is uploaded. Changing any
    /// snapshot restarts progressive sampling.
    pub fn set_volumes(&mut self, grids: &[VolumeGrid]) -> Result<(), GpuError> {
        if same(&self.volumes, grids) {
            return Ok(());
        }
        if grids.len() > MAX_GRIDS {
            return Err(GpuError::Limit("expected at most eight volume grids"));
        }
        let mut steps = 0;
        for grid in grids {
            let (lo, hi) = grid.bounds();
            let size = grid.dimensions();
            let spacing = (hi - lo) / Vec3::from_array(size.map(|n| n as f32));
            if !spacing.is_finite() || spacing.min_element() < f32::MIN_POSITIVE {
                return Err(GpuError::Limit("volume spacing outside GPU float range"));
            }
            steps += size.into_iter().sum::<u32>();
            if steps > 16384 {
                return Err(GpuError::Limit("combined volume dimensions exceed 16384"));
            }
        }
        self.volumes = grids.to_vec();
        self.reset();
        Ok(())
    }
}

impl Atlas {
    pub(super) fn grids(&mut self, grids: &[VolumeGrid]) -> Result<(), GpuError> {
        if grids.is_empty() {
            return Ok(());
        }
        // Reserve words 1..3 and all descriptors before variable-length data.
        debug_assert_eq!(self.data.len(), 1);
        self.offset(3 + DESCRIPTOR * grids.len())?;
        self.data.resize(4 + DESCRIPTOR * grids.len(), 0);
        self.data[1] = grids.len() as u32;
        for (i, grid) in grids.iter().enumerate() {
            let (lo, hi) = grid.bounds();
            let m = grid.medium();
            let phase = match m.phase {
                Phase::Isotropic => 0.,
                Phase::HenyeyGreenstein(g) => g,
                Phase::Rayleigh => 2.,
            };
            let values = grid.voxels();
            let emissive = values.iter().any(|v| v.emission != Vec3::ZERO);
            let stride = if emissive { 4 } else { 1 };
            let offset = self.offset(stride * values.len())?;
            let size = grid.dimensions();
            self.data[2] += size.into_iter().sum::<u32>() + 1;
            self.data[3] |= u32::from(m.scattering > 0.);
            let a = 4 + DESCRIPTOR * i;
            self.data[a..a + 4].copy_from_slice(&lo.extend(phase).to_array().map(f32::to_bits));
            self.data[a + 4..a + 7].copy_from_slice(&hi.to_array().map(f32::to_bits));
            self.data[a + 7] = offset;
            self.data[a + 8..a + 11].copy_from_slice(&size);
            self.data[a + 11] = stride as u32;
            self.data[a + 12..a + 16].copy_from_slice(
                &m.absorption
                    .extend(m.scattering)
                    .to_array()
                    .map(f32::to_bits),
            );
            if emissive {
                self.data.extend(
                    values
                        .iter()
                        .flat_map(|v| v.emission.extend(v.density).to_array().map(f32::to_bits)),
                );
            } else {
                self.data.extend(values.iter().map(|v| v.density.to_bits()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace::{VolumeMedium, Voxel};

    #[test]
    fn snapshots_share_storage_and_pack_only_present_voxel_channels() {
        let build = |emission| {
            VolumeGrid::from_fn(
                Vec3::ZERO,
                Vec3::ONE,
                [2, 1, 1],
                VolumeMedium {
                    scattering: 0.5,
                    phase: Phase::Rayleigh,
                    ..Default::default()
                },
                |p| Voxel {
                    density: p.x,
                    emission,
                },
            )
            .unwrap()
        };
        let grids = [build(Vec3::ZERO), build(Vec3::Y)];
        assert!(same(&grids, &grids.clone()));
        assert!(!same(&grids, &[grids[0].clone(), build(Vec3::Y)]));
        let start = 4 + 2 * DESCRIPTOR;
        let bytes = (start + 2 + 8) * size_of::<u32>();
        let mut atlas = Atlas::new(bytes);
        atlas.grids(&grids).unwrap();
        assert_eq!(atlas.data[1], 2);
        assert_eq!(atlas.data[3], 1);
        assert_eq!(atlas.data[4 + 7] as usize, start);
        assert_eq!(atlas.data[4 + DESCRIPTOR + 7] as usize, start + 2);
        let values: Vec<_> = atlas.data[start..]
            .iter()
            .copied()
            .map(f32::from_bits)
            .collect();
        assert_eq!(values, [0.25, 0.75, 0., 1., 0., 0.25, 0., 1., 0., 0.75]);
        assert!(Atlas::new(bytes - 4).grids(&grids).is_err());
    }
}

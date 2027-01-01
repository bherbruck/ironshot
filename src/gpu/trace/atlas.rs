pub(super) use super::super::atlas::Atlas;
use super::GpuError;
use crate::Instance;

impl Atlas {
    pub fn maps(&mut self, inst: &Instance) -> Result<([u32; 4], [u32; 4]), GpuError> {
        let Some(set) = &inst.textures else {
            return Ok(([inst.id, 0, 0, 0], [0; 4]));
        };
        let keys = [
            inst.id,
            self.sampler(set.normal.as_ref())?,
            set.normal_scale.to_bits(),
            u32::from(inst.mesh.tangents().is_some()),
        ];
        // The last lane points at two independent samplers. A shared image
        // still uploads once, even when the red and green transforms differ.
        let transmission = self.sampler(set.transmission_texture())?;
        let thickness = self.sampler(set.thickness_texture())?;
        let optics = if transmission == 0 && thickness == 0 {
            0
        } else {
            let offset = self.offset(2)?;
            self.data.extend([transmission, thickness]);
            offset
        };
        let maps = [
            self.sampler(set.base_color.as_ref())?,
            self.sampler(set.metallic_roughness.as_ref())?,
            self.sampler(set.emission.as_ref())?,
            optics,
        ];
        Ok((keys, maps))
    }

    pub fn attributes(&mut self, inst: &Instance, indices: [u32; 3]) -> Result<u32, GpuError> {
        let Some(set) = &inst.textures else {
            return Ok(0);
        };
        let Some(uvs) = inst.mesh.uvs() else {
            return Ok(0);
        };
        let tangents = inst.mesh.tangents().filter(|_| set.normal.is_some());
        let offset = self.offset(if tangents.is_some() { 18 } else { 6 })?;
        for index in indices {
            self.data
                .extend(uvs[index as usize].to_array().map(f32::to_bits));
        }
        if let Some(tangents) = tangents {
            let sign = inst.transform.determinant().signum();
            for index in indices {
                let t = tangents[index as usize];
                let transformed = inst
                    .transform
                    .transform_vector3(t.truncate())
                    .extend(t.w * sign);
                self.data.extend(transformed.to_array().map(f32::to_bits));
            }
        }
        Ok(offset)
    }
}

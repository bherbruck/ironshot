pub(super) use super::super::atlas::Atlas;
use super::GpuError;
use crate::Instance;

impl Atlas {
    pub fn maps(&mut self, inst: &Instance, film: u32) -> Result<([u32; 4], [u32; 4]), GpuError> {
        let set = inst.textures.as_deref();
        if set.is_none() && film == 0 {
            return Ok(([inst.id, 0, 0, 0], [0; 4]));
        }
        let keys = [
            inst.id,
            self.sampler(set.and_then(|t| t.normal.as_ref()))?,
            set.map_or(0, |t| t.normal_scale.to_bits()),
            u32::from(inst.mesh.tangents().is_some()),
        ];
        // One optional optics record points to transmission, volume
        // thickness and the surface film. A uniform film needs no UVs.
        let transmission = self.sampler(set.and_then(|t| t.transmission_texture()))?;
        let thickness = self.sampler(set.and_then(|t| t.thickness_texture()))?;
        let optics = if transmission == 0 && thickness == 0 && film == 0 {
            0
        } else {
            let offset = self.offset(3)?;
            self.data.extend([transmission, thickness, film]);
            offset
        };
        let maps = [
            self.sampler(set.and_then(|t| t.base_color.as_ref()))?,
            self.sampler(set.and_then(|t| t.metallic_roughness.as_ref()))?,
            self.sampler(set.and_then(|t| t.emission.as_ref()))?,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Material, Mesh, shading::Iridescence};
    use glam::Vec3;

    #[test]
    fn a_uniform_film_needs_neither_textures_nor_vertex_attributes() {
        let mesh = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]]).unwrap();
        let mut part = Instance::new(mesh, Material::glass());
        let mut atlas = Atlas::new(40);
        assert_eq!(atlas.iridescence(&part).unwrap(), 0);
        assert_eq!(atlas.maps(&part, 0).unwrap().1, [0; 4]);
        part.material.iridescence = Some(Iridescence {
            factor: 0.7,
            ..Default::default()
        });
        let film = atlas.iridescence(&part).unwrap();
        assert_ne!(film, 0);
        let (_, maps) = atlas.maps(&part, film).unwrap();
        assert_eq!(&atlas.data[maps[3] as usize..], &[0, 0, film]);
        assert_eq!(atlas.attributes(&part, [0, 1, 2]).unwrap(), 0);
        assert!(atlas.maps(&part, film).is_err());
    }
}

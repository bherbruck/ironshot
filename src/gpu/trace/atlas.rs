//! The compute stage has a portable limit of eight storage bindings. Pack
//! RGBA8 texels, sampler descriptors and optional vertex attributes into
//! one word-addressed arena. Zero is a null offset.
use super::GpuError;
use crate::{
    Instance,
    texture::{Filter, TextureMap, Wrap},
};
use std::collections::HashMap;

pub(super) struct Atlas {
    pub data: Vec<u32>,
    pixels: HashMap<usize, u32>,
    limit: usize,
}

fn wrap(mode: Wrap) -> u32 {
    match mode {
        Wrap::Repeat => 0,
        Wrap::Mirror => 1,
        Wrap::Clamp => 2,
    }
}

impl Atlas {
    pub fn new(limit: usize) -> Self {
        Self {
            data: vec![0],
            pixels: HashMap::new(),
            limit: limit / 4,
        }
    }

    fn offset(&self, additional: usize) -> Result<u32, GpuError> {
        if additional > self.limit - self.data.len() {
            return Err(GpuError::Limit("trace texture atlas"));
        }
        Ok(self.data.len() as u32)
    }

    fn sampler(&mut self, map: Option<&TextureMap>) -> Result<u32, GpuError> {
        let Some(map) = map else { return Ok(0) };
        let tex = &map.texture;
        let bytes = tex.rgba();
        let id = bytes.as_ptr().addr();
        let pixels = if let Some(&offset) = self.pixels.get(&id) {
            offset
        } else {
            let offset = self.offset(bytes.len() / 4)?;
            self.data.extend(
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(u32::from_le_bytes),
            );
            self.pixels.insert(id, offset);
            offset
        };
        let offset = self.offset(10)?;
        let flags = wrap(map.wrap_u)
            | (wrap(map.wrap_v) << 2)
            | (u32::from(map.filter == Filter::Nearest) << 4);
        self.data.extend([pixels, tex.width(), tex.height(), flags]);
        self.data
            .extend(map.transform.to_cols_array().map(f32::to_bits));
        Ok(offset)
    }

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
        let maps = [
            self.sampler(set.base_color.as_ref())?,
            self.sampler(set.metallic_roughness.as_ref())?,
            self.sampler(set.emission.as_ref())?,
            self.sampler(set.transmission.as_ref())?,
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

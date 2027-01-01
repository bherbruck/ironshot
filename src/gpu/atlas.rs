//! Shared preview and path tracing atlas. A single storage binding fits
//! WebGPU's storage buffer budget. All offsets address u32 words, with
//! zero reserved for missing maps. See sampler.wgsl for descriptor layout.
use super::GpuError;
use crate::Instance;
use crate::texture::{Filter, TextureMap, Wrap};
use std::collections::HashMap;

pub(super) struct Atlas {
    pub data: Vec<u32>,
    pixels: HashMap<usize, u32>,
    limit: usize,
}

pub(super) fn film_parameters(instance: &Instance) -> [f32; 4] {
    instance.material.iridescence.map_or([0.; 4], |film| {
        [film.factor, film.ior, film.minimum_nm, film.maximum_nm]
    })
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
            limit: (limit / 4).min(u32::MAX as usize),
        }
    }

    // Word zero is never a sampler. Use it to locate the lighting table
    // without disturbing the fixed volume header or adding a WebGPU binding.
    pub fn ggx_energy(&mut self) -> Result<(), GpuError> {
        let words = crate::shading::energy::TABLE.as_chunks::<4>().0;
        self.data[0] = self.offset(words.len())?;
        self.data
            .extend(words.iter().copied().map(u32::from_le_bytes));
        Ok(())
    }

    pub fn offset(&self, additional: usize) -> Result<u32, GpuError> {
        if additional > self.limit.saturating_sub(self.data.len()) {
            return Err(GpuError::Limit("texture atlas"));
        }
        Ok(self.data.len() as u32)
    }

    // Tracing stores a single record. Preview keeps the scalar values on the
    // draw instance and caches the two samplers with the other texture maps.
    pub fn iridescence(&mut self, instance: &Instance) -> Result<u32, GpuError> {
        let params = film_parameters(instance);
        let [factor, ior, minimum, maximum] = params;
        let set = instance
            .textures
            .as_deref()
            .filter(|_| instance.mesh.uvs().is_some());
        let thickness = set.and_then(|s| s.iridescence_thickness_texture());
        // Reversed endpoints are legal. Green zero can select a nonzero
        // thickness even if the uniform film would be invisible.
        if factor == 0. || ior == 1. || (maximum == 0. && (minimum == 0. || thickness.is_none())) {
            return Ok(0);
        }
        let red = self.sampler(set.and_then(|s| s.iridescence_texture()))?;
        let green = self.sampler(thickness)?;
        let offset = self.offset(6)?;
        self.data.extend(params.map(f32::to_bits));
        self.data.extend([red, green]);
        Ok(offset)
    }

    pub fn sampler(&mut self, map: Option<&TextureMap>) -> Result<u32, GpuError> {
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
}

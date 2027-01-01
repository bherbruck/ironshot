//! Shared preview and path tracing atlas. A single storage binding fits
//! WebGPU's storage buffer budget. All offsets address u32 words, with
//! zero reserved for missing maps. See sampler.wgsl for descriptor layout.
use super::GpuError;
use crate::texture::{Filter, TextureMap, Wrap};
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
            limit: (limit / 4).min(u32::MAX as usize),
        }
    }

    pub fn offset(&self, additional: usize) -> Result<u32, GpuError> {
        if additional > self.limit.saturating_sub(self.data.len()) {
            return Err(GpuError::Limit("texture atlas"));
        }
        Ok(self.data.len() as u32)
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

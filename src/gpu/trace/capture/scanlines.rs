//! Streaming single-part EXR. Uncompressed rows have fixed offsets, so the
//! first band can include the complete header and seek table. The browser
//! never needs an extra full-film copy in the Wasm heap.
use super::{INTERACTIONS, LightPass};
use exr::{
    meta::{BlockDescription, header::Header, magic_number},
    prelude::{ChannelDescription, Compression, LineOrder, MetaData, Result, SampleType},
};

const STRIDE: usize = (1 + INTERACTIONS) * 16;

pub(super) struct Scanlines {
    width: usize,
    height: usize,
    samples: f32,
    // Channel name and byte offset into the shader's array of vec4s.
    channels: Vec<(String, usize)>,
}

impl Scanlines {
    pub(super) fn new(width: u32, height: u32, samples: u32) -> Self {
        let mut channels = vec![("ViewLayer.Combined.A".into(), 12)];
        for (slot, layer) in std::iter::once("Combined")
            .chain(LightPass::ALL.map(LightPass::name))
            .enumerate()
        {
            for (index, component) in ["R", "G", "B"].iter().enumerate() {
                channels.push((
                    format!("ViewLayer.{layer}.{component}"),
                    16 * slot + 4 * index,
                ));
            }
        }
        channels.sort_unstable();
        Self {
            width: width as usize,
            height: height as usize,
            samples: samples as f32,
            channels,
        }
    }

    pub(super) fn band(&self, start: u32, data: &[u8]) -> Result<Vec<u8>> {
        let line_bytes = self.width * self.channels.len() * 4;
        let rows = data.chunks_exact(self.width * STRIDE);
        debug_assert!(rows.remainder().is_empty() && start as usize + rows.len() <= self.height);
        let mut out = Vec::new();
        if start == 0 {
            let channels = self
                .channels
                .iter()
                .map(|(name, _)| ChannelDescription::new(name.as_str(), SampleType::F32, true))
                .collect();
            let mut header = Header::new("".into(), (self.width, self.height), channels)
                .with_encoding(
                    Compression::Uncompressed,
                    BlockDescription::ScanLines,
                    LineOrder::Increasing,
                );
            header.own_attributes.layer_name = None;
            magic_number::write(&mut out)?;
            MetaData::validate(std::slice::from_ref(&header), true)?.write(&mut out)?;
            header.write(&mut out)?;
            let first = out.len() + self.height * 8;
            for row in 0..self.height {
                out.extend_from_slice(&((first + row * (8 + line_bytes)) as u64).to_le_bytes());
            }
        }
        out.reserve(rows.len() * (8 + line_bytes));
        for (dy, row) in rows.enumerate() {
            out.extend_from_slice(&(start + dy as u32).to_le_bytes());
            out.extend_from_slice(&(line_bytes as u32).to_le_bytes());
            for &(_, offset) in &self.channels {
                for pixel in row.as_chunks::<STRIDE>().0 {
                    // Divide both coverage and radiance by the full sample
                    // count for premultiplied RGB, including fractional fog.
                    let value = f32::from_le_bytes(pixel[offset..offset + 4].try_into().unwrap());
                    out.extend_from_slice(&(value / self.samples).to_le_bytes());
                }
            }
        }
        Ok(out)
    }
}

#[cfg(all(test, feature = "cycles"))]
#[test]
fn exr_roundtrip_multiple_bands_and_fractional_coverage() {
    use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
    let file = Scanlines::new(3, 3, 4);
    let mut pixels = [[0_f32; STRIDE / 4]; 9];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        pixel[3] = 0.5;
        for slot in 1..=INTERACTIONS {
            for c in 0..3 {
                let x = (i * 100 + slot * 3 + c) as f32;
                pixel[slot * 4 + c] = x;
                pixel[c] += x;
            }
        }
    }
    let mut data = file.band(0, bytemuck::cast_slice(&pixels[..6])).unwrap();
    data.extend(file.band(2, bytemuck::cast_slice(&pixels[6..])).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("light.exr");
    std::fs::write(&path, data).unwrap();
    let decoded = read_first_flat_layer_from_file(path).unwrap();
    assert_eq!(decoded.layer_data.size.0, 3);
    let channels = decoded.layer_data.channel_data.list;
    assert_eq!(channels.len(), 34);
    for (channel, (name, offset)) in channels.iter().zip(&file.channels) {
        assert_eq!(channel.name.to_string(), *name);
        let FlatSamples::F32(ref samples) = channel.sample_data else {
            panic!()
        };
        assert_eq!(samples, &pixels.map(|p| p[offset / 4] / 4.));
    }
}

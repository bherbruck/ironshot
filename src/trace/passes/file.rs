//! Blender-compatible named passes and embedded Cryptomatte manifests.
use super::{Coverage, LightPass, LightPasses, Passes, Surface};
use crate::Frame;
use anyhow::{Result, ensure};
use exr::prelude::{
    AnyChannel, AnyChannels, AttributeValue, FlatSamples, Image, Text, WritableImage,
};
use glam::Vec3;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

const OBJECT: &str = "ViewLayer.CryptoObject";
const MATERIAL: &str = "ViewLayer.CryptoMaterial";
type Channel = AnyChannel<FlatSamples>;

/// Build a single-part EXR with named ViewLayer passes. Additional
/// value and color AOVs may be derived from the raw center-ray samples.
/// Use the same object names on every frame of an animation.
pub struct Multilayer<'a> {
    frame: &'a Frame,
    passes: &'a Passes,
    lighting: Option<&'a LightPasses>,
    names: BTreeMap<u32, String>,
    finishes: BTreeMap<u32, String>,
    extra: Vec<Channel>,
}

impl<'a> Multilayer<'a> {
    pub fn new(frame: &'a Frame, passes: &'a Passes) -> Result<Self> {
        ensure!(
            frame.linear().is_some(),
            "enable linear beauty output before rendering"
        );
        ensure!(
            [frame.width(), frame.height()] == passes.size(),
            "beauty and data sizes differ"
        );
        Ok(Self {
            frame,
            passes,
            lighting: None,
            names: BTreeMap::new(),
            finishes: BTreeMap::new(),
            extra: Vec::new(),
        })
    }

    /// Include additive path-traced lighting passes, premultiplied by the same
    /// alpha as Combined. This replaces the pinhole Emit channel with the
    /// actual filtered camera-visible emission. DiffCol stays informational.
    pub fn lighting(&mut self, lighting: &'a LightPasses) -> Result<&mut Self> {
        ensure!(
            self.passes.size() == lighting.size(),
            "lighting pass size differs from beauty"
        );
        ensure!(self.lighting.is_none(), "lighting passes already attached");
        for pass in LightPass::ALL {
            if pass != LightPass::Emission {
                self.check(pass.name())?;
            }
        }
        for group in lighting.group_names() {
            let prefix = format!("ViewLayer.Combined_{group}.");
            ensure!(
                !self
                    .extra
                    .iter()
                    .any(|c| c.name.to_string().starts_with(&prefix)),
                "light group {group} collides with an existing AOV"
            );
        }
        self.lighting = Some(lighting);
        Ok(self)
    }

    /// Assign a stable UTF-8 name to a part. Unnamed parts use Part.N.
    pub fn name(&mut self, part: u32, name: impl Into<String>) -> Result<&mut Self> {
        let name = name.into();
        ensure!(
            part != 0 && !name.is_empty() && !name.contains('\0'),
            "invalid matte name or ID"
        );
        self.names.insert(part, name);
        Ok(self)
    }

    /// Give a material Cryptomatte ID a stable name. Defaults to Material.N.
    pub fn material_name(&mut self, id: u32, name: impl Into<String>) -> Result<&mut Self> {
        ensure!(
            self.passes.material_coverage.is_some(),
            "material coverage was not requested"
        );
        let name = name.into();
        ensure!(
            id != 0 && !name.is_empty() && !name.contains('\0'),
            "invalid material name or ID"
        );
        self.finishes.insert(id, name);
        Ok(self)
    }

    pub fn value(&mut self, name: &str, f: impl Fn(&Surface) -> f32) -> Result<&mut Self> {
        self.check(name)?;
        self.extra.push(float(
            &format!("{name}.X"),
            self.passes.surfaces.iter().map(f),
        ));
        Ok(self)
    }
    pub fn color(&mut self, name: &str, f: impl Fn(&Surface) -> Vec3) -> Result<&mut Self> {
        self.check(name)?;
        for (i, c) in ["R", "G", "B"].iter().enumerate() {
            self.extra.push(float(
                &format!("{name}.{c}"),
                self.passes.surfaces.iter().map(|p| f(p)[i]),
            ));
        }
        Ok(self)
    }
    fn check(&self, name: &str) -> Result<()> {
        let prefix = format!("ViewLayer.{name}.");
        ensure!(
            (1..=48).contains(&name.len())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && !name.starts_with("Crypto")
                && !(self.lighting.is_some()
                    && LightPass::ALL.iter().any(|pass| pass.name() == name))
                && !self.lighting.is_some_and(|lights| lights
                    .group_names()
                    .iter()
                    .any(|group| name.strip_prefix("Combined_") == Some(group.as_str())))
                && !matches!(
                    name,
                    "Combined"
                        | "Depth"
                        | "Normal"
                        | "Position"
                        | "UV"
                        | "Vector"
                        | "DiffCol"
                        | "Emit"
                        | "Roughness"
                        | "Metallic"
                        | "IndexOB"
                        | "IndexMA"
                        | "Material"
                        | "Part"
                        | "Face"
                        | "NDC"
                        | "VectorValid"
                )
                && !self
                    .extra
                    .iter()
                    .any(|c| c.name.to_string().starts_with(&prefix)),
            "reserved, invalid or duplicate pass name {name}"
        );
        Ok(())
    }

    pub fn write(mut self, path: impl AsRef<Path>) -> Result<()> {
        let frame = self.frame;
        let linear = frame.linear().unwrap();
        let surface = &self.passes.surfaces;
        let mut channels = self.extra;
        let alpha = |i: usize| frame.rgba()[4 * i + 3] as f32 / 255.;
        for (i, c) in ["R", "G", "B"].iter().enumerate() {
            channels.push(float(
                &format!("Combined.{c}"),
                linear.iter().enumerate().map(|(p, v)| v[i] * alpha(p)),
            ));
        }
        channels.push(float("Combined.A", (0..linear.len()).map(alpha)));
        let mut scalar = |name: &str, f: fn(&Surface) -> f32| {
            channels.push(float(name, surface.iter().map(f)));
        };
        scalar("Depth.Z", |p| if p.part == 0 { 1e10 } else { p.depth });
        scalar("IndexOB.X", |p| p.part as f32);
        scalar("UV.U", |p| p.uv.x);
        scalar("UV.V", |p| p.uv.y);
        scalar("UV.A", |p| f32::from(p.part != 0));
        scalar("Roughness.X", |p| p.roughness);
        scalar("Metallic.X", |p| p.metallic);
        // Cycles stores previous minus current, then current minus next,
        // in bottom-left image coordinates.
        scalar("Vector.X", |p| p.previous.x);
        scalar("Vector.Y", |p| -p.previous.y);
        scalar("Vector.Z", |p| -p.next.x);
        scalar("Vector.W", |p| p.next.y);
        scalar("VectorValid.X", |p| f32::from(p.valid[0]));
        scalar("VectorValid.Y", |p| f32::from(p.valid[1]));
        for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
            channels.push(float(
                &format!("Normal.{axis}"),
                surface.iter().map(|p| p.normal[i]),
            ));
            channels.push(float(
                &format!("Position.{axis}"),
                surface.iter().map(|p| p.position[i]),
            ));
        }
        for (i, c) in ["R", "G", "B"].iter().enumerate() {
            channels.push(float(
                &format!("DiffCol.{c}"),
                surface.iter().map(|p| p.albedo[i]),
            ));
            if let Some(lights) = self.lighting {
                for (index, group) in lights.group_names().iter().enumerate() {
                    channels.push(float(
                        &format!("Combined_{group}.{c}"),
                        (0..linear.len()).map(|p| lights.group_pixel(p)[index][i] * alpha(p)),
                    ));
                }
                for pass in LightPass::ALL {
                    channels.push(float(
                        &format!("{}.{c}", pass.name()),
                        lights
                            .pixels()
                            .iter()
                            .enumerate()
                            .map(|(p, layers)| layers[pass][i] * alpha(p)),
                    ));
                }
            } else {
                channels.push(float(
                    &format!("Emit.{c}"),
                    surface.iter().map(|p| p.emission[i]),
                ));
            }
        }
        channels.push(float("NDC.Z", frame.depth().iter().copied()));
        for (name, data) in [
            ("ViewLayer.Part.ID", frame.ids()),
            ("ViewLayer.Face.ID", frame.faces()),
        ] {
            channels.push(AnyChannel::new(name, FlatSamples::U32(data.to_vec())));
        }

        // Keep selections valid across a sequence when an animated part
        // leaves the frame or is fully hidden behind another assembly.
        if let Some(ids) = self.passes.material_ids() {
            for (part, material) in ids.assignments() {
                self.names
                    .entry(part)
                    .or_insert_with(|| format!("Part.{part}"));
                self.finishes
                    .entry(material)
                    .or_insert_with(|| format!("Material.{material}"));
            }
        }
        let mut metadata = Vec::new();
        matte_channels(
            &mut channels,
            &mut metadata,
            OBJECT,
            "Part",
            &self.passes.coverage,
            self.names,
        )?;
        if let (Some(ids), Some(mattes)) =
            (self.passes.material_ids(), self.passes.material_coverage())
        {
            let data: Vec<_> = surface.iter().map(|s| ids.get(s.part)).collect();
            channels.push(float("IndexMA.X", data.iter().map(|&id| id as f32)));
            channels.push(AnyChannel::new(
                "ViewLayer.Material.ID",
                FlatSamples::U32(data),
            ));
            matte_channels(
                &mut channels,
                &mut metadata,
                MATERIAL,
                "Material",
                mattes,
                self.finishes,
            )?;
        }
        let mut image = Image::from_channels(
            (frame.width() as usize, frame.height() as usize),
            AnyChannels::sort(channels.into_iter().collect()),
        );
        image.layer_data.attributes.other.extend(metadata);
        image.write().to_file(path)?;
        Ok(())
    }
}

fn matte_channels(
    channels: &mut Vec<Channel>,
    metadata: &mut Vec<(Text, AttributeValue)>,
    layer: &str,
    fallback: &str,
    coverage: &[Coverage],
    mut names: BTreeMap<u32, String>,
) -> Result<()> {
    for pixel in coverage {
        for &(id, _) in pixel.0.iter().take_while(|(id, _)| *id != 0) {
            names
                .entry(id)
                .or_insert_with(|| format!("{fallback}.{id}"));
        }
    }
    let mut manifest = BTreeMap::new();
    let mut codes = HashMap::new();
    let mut unique = HashSet::new();
    for (id, name) in names {
        let hash = murmur(name.as_bytes());
        let bits = as_id(hash);
        ensure!(
            unique.insert(bits),
            "duplicate Cryptomatte name or ID collision for {name}"
        );
        manifest.insert(name, format!("{hash:08x}"));
        codes.insert(id, f32::from_bits(bits));
    }
    codes.insert(0, 0.);
    for rank in 0..6 {
        let (id, weight) = if rank % 2 == 0 {
            ("r", "g")
        } else {
            ("b", "a")
        };
        let base = format!("{}{:02}", &layer["ViewLayer.".len()..], rank / 2);
        channels.push(float(
            &format!("{base}.{id}"),
            coverage.iter().map(|p| codes[&p.0[rank].0]),
        ));
        channels.push(float(
            &format!("{base}.{weight}"),
            coverage.iter().map(|p| p.0[rank].1),
        ));
    }

    let digest = format!("{:08x}", murmur(layer.as_bytes()));
    let json = serde_json::to_string(&manifest)?;
    for (key, value) in [
        ("name", layer),
        ("hash", "MurmurHash3_32"),
        ("conversion", "uint32_to_float32"),
        ("manifest", json.as_str()),
    ] {
        let k = format!("cryptomatte/{}/{key}", &digest[..7]);
        metadata.push((
            Text::from(k.as_str()),
            AttributeValue::Text(Text::from_slice_unchecked(value.as_bytes())),
        ));
    }
    Ok(())
}

fn float(name: &str, samples: impl Iterator<Item = f32>) -> Channel {
    let name = format!("ViewLayer.{name}");
    AnyChannel::new(name.as_str(), FlatSamples::F32(samples.collect()))
}

// Cryptomatte's required MurmurHash3 x86_32 with seed zero. This format
// hashes the original UTF-8 bytes and stores the unmodified hex in JSON.
fn murmur(bytes: &[u8]) -> u32 {
    let block = |x: u32| {
        x.wrapping_mul(0xcc9e2d51)
            .rotate_left(15)
            .wrapping_mul(0x1b873593)
    };
    let (words, tail) = bytes.as_chunks::<4>();
    let mut state = 0u32;
    for &word in words {
        state ^= block(u32::from_le_bytes(word));
        state = state
            .rotate_left(13)
            .wrapping_mul(5)
            .wrapping_add(0xe6546b64);
    }
    let mut last = [0; 4];
    last[..tail.len()].copy_from_slice(tail);
    state ^= block(u32::from_le_bytes(last)) ^ bytes.len() as u32;
    state = (state ^ (state >> 16)).wrapping_mul(0x85ebca6b);
    state = (state ^ (state >> 13)).wrapping_mul(0xc2b2ae35);
    state ^ (state >> 16)
}

fn as_id(raw: u32) -> u32 {
    match (raw >> 23) & 255 {
        0 | 255 => raw ^ (1 << 23),
        _ => raw,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_blender_42_manifest() {
        assert_eq!(murmur(b"Cube"), 0xa8fce865);
        assert_eq!(murmur(b"Material"), 0x3913209d);
        assert_eq!(murmur(OBJECT.as_bytes()) >> 4, 0x542cafa);
        assert_eq!(as_id(0), 1 << 23);
        assert_eq!(as_id(0xff80_0000), 0xff00_0000);
    }
}

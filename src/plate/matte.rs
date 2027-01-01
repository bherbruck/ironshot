//! Read ranked coverage from Ironshot EXR. Preserve IDs as raw f32 bits.
use super::{Pixels, check_file, check_size};
use anyhow::{Context, Result, ensure};
use exr::prelude::*;
use std::{
    collections::{BTreeMap, HashMap},
    io::Write,
    path::Path,
};

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Selection {
    Object(String),
    Material(String),
}

const OBJECT: &str = "ViewLayer.CryptoObject";
const MATERIAL: &str = "ViewLayer.CryptoMaterial";

struct Matte<'a> {
    file: &'a Path,
    family: &'static str,
    names: BTreeMap<String, u32>,
    pixels: usize,
}

impl<'a> Matte<'a> {
    fn open(file: &'a Path, family: &'static str, image: &Pixels) -> Result<Self> {
        check_file(file)?;
        let headers = MetaData::read_from_file(file, false)?.headers;
        ensure!(headers.len() == 1, "mattes require a single-part EXR");
        let h = &headers[0];
        let size = h.layer_size;
        check_size(size.width(), size.height())?;
        ensure!(
            (image.width, image.height) == (size.width(), size.height()),
            "matte dimensions differ from beauty"
        );
        let text: HashMap<_, _> = h
            .own_attributes
            .other
            .iter()
            .chain(&h.shared_attributes.other)
            .filter_map(|(k, v)| match v {
                AttributeValue::Text(s) => Some((k.to_string(), s.bytes())),
                _ => None,
            })
            .collect();
        let key = text
            .iter()
            .find_map(|(key, &name)| {
                if name == family.as_bytes() && key.starts_with("cryptomatte/") {
                    key.strip_suffix("/name")
                } else {
                    None
                }
            })
            .with_context(|| format!("missing {family} manifest"))?;
        let field = |suffix: &str| {
            text.get(&format!("{key}/{suffix}"))
                .copied()
                .with_context(|| format!("missing {family} {suffix}"))
        };
        ensure!(
            field("hash")? == b"MurmurHash3_32" && field("conversion")? == b"uint32_to_float32",
            "unsupported Cryptomatte encoding"
        );
        let json: BTreeMap<String, String> = serde_json::from_slice(field("manifest")?)?;
        let mut names = BTreeMap::new();
        for (name, hex) in json {
            ensure!(
                hex.len() == 8 && !name.is_empty(),
                "malformed matte name or code"
            );
            let mut id = u32::from_str_radix(&hex, 16)?;
            if matches!((id >> 23) & 255, 0 | 255) {
                id ^= 1 << 23;
            }
            names.insert(name, id);
        }
        Ok(Self {
            file,
            family,
            names,
            pixels: size.area(),
        })
    }

    fn pairs(&self, mut consume: impl FnMut(&[[f32; 4]]) -> Result<()>) -> Result<()> {
        for rank in 0..3 {
            let [r, g, b, a] =
                ["r", "g", "b", "a"].map(|c| format!("{}{:02}.{c}", self.family, rank));
            let data = read()
                .no_deep_data()
                .largest_resolution_level()
                .specific_channels()
                .required(r.as_str())
                .required(g.as_str())
                .required(b.as_str())
                .required(a.as_str())
                .collect_pixels(
                    |size, _| (size.width(), vec![[0.; 4]; size.area()]),
                    |(width, dst), p, (r, g, b, a): (f32, f32, f32, f32)| {
                        dst[p.y() * *width + p.x()] = [r, g, b, a]
                    },
                )
                .first_valid_layer()
                .all_attributes()
                .from_file(self.file)?
                .layer_data
                .channel_data
                .pixels
                .1;
            ensure!(
                data.len() == self.pixels
                    && data
                        .iter()
                        .all(|p| [p[1], p[3]].iter().all(|w| (0. ..=1.).contains(w))),
                "invalid matte weights"
            );
            consume(&data)?;
        }
        Ok(())
    }
}

impl Selection {
    pub(super) fn isolate(
        &self,
        file: &Path,
        base: &mut Pixels,
        lights: &mut [Pixels],
    ) -> Result<()> {
        let (family, name) = match self {
            Self::Object(name) => (OBJECT, name),
            Self::Material(name) => (MATERIAL, name),
        };
        let matte = Matte::open(file, family, base)?;
        let id = *matte
            .names
            .get(name)
            .with_context(|| format!("unknown {family} name {name:?}"))?;
        let mut weights = vec![0f32; matte.pixels];
        matte.pairs(|ranks| {
            for (value, p) in weights.iter_mut().zip(ranks) {
                for i in [0, 2] {
                    if p[i].to_bits() == id {
                        *value += p[i + 1];
                    }
                }
            }
            Ok(())
        })?;
        // Replace the original alpha by the selected coverage before filtering.
        for (i, (color, w)) in base.data.iter_mut().zip(weights).enumerate() {
            let factor = if color.w > 0. {
                w.min(1.) / color.w
            } else {
                0.
            };
            *color *= factor;
            for light in &mut *lights {
                light.data[i] *= factor;
            }
        }
        Ok(())
    }
}

/// Pack a local 16-bit name index and a coverage byte per rank.
pub(super) fn pack(file: &Path, image: &Pixels, out: &mut impl Write) -> Result<Vec<Vec<String>>> {
    let mut tables = Vec::new();
    let mut plane = vec![0u8; image.data.len() * 3];
    for family in [OBJECT, MATERIAL] {
        let matte = Matte::open(file, family, image)?;
        ensure!(
            matte.names.len() <= 65535,
            "too many matte names for the browser mixer"
        );
        let mut indices = HashMap::new();
        for (i, &id) in matte.names.values().enumerate() {
            ensure!(
                indices.insert(id, (i + 1) as u16).is_none(),
                "duplicate matte ID"
            );
        }
        matte.pairs(|ranks| {
            for offset in [0, 2] {
                let n = ranks.len();
                for (i, p) in ranks.iter().enumerate() {
                    let code = p[offset].to_bits();
                    let slot = if code == 0 {
                        0
                    } else {
                        *indices
                            .get(&code)
                            .context("matte ID missing from manifest")?
                    };
                    [plane[i], plane[n + i]] = slot.to_le_bytes();
                    plane[2 * n + i] = (p[offset + 1] * 255.).round() as u8;
                }
                out.write_all(&plane)?;
            }
            Ok(())
        })?;
        tables.push(matte.names.into_keys().collect());
    }
    Ok(tables)
}

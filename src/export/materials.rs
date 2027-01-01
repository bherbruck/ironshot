use super::{ExportError, binary::Buffers};
use crate::{
    Material,
    shading::AlphaMode,
    texture::{Filter, TextureMap, TextureSet, Wrap},
};
use glam::{Affine2, Vec2, Vec3};
use image::{ImageEncoder, codecs::png::PngEncoder};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};

#[derive(Default)]
pub(super) struct Materials {
    records: Vec<Value>,
    images: Vec<Value>,
    textures: Vec<Value>,
    samplers: Vec<Value>,
    extensions: BTreeSet<String>,
    image_ids: HashMap<*const u8, usize>,
    sampler_ids: HashMap<[u32; 3], usize>,
    texture_ids: HashMap<(usize, usize), usize>,
    material_ids: HashMap<Value, usize>,
}

impl Materials {
    fn texture(&mut self, map: &TextureMap, data: &mut Buffers) -> Result<Value, ExportError> {
        let image = &map.texture;
        // The scene and its variants hold each shared texture alive for the entire export.
        let key = image.rgba().as_ptr();
        let source = if let Some(&id) = self.image_ids.get(&key) {
            id
        } else {
            let mut png = Vec::new();
            PngEncoder::new(&mut png).write_image(
                image.rgba(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )?;
            let view = data.image(&png)?;
            let index = self.images.len();
            self.images
                .push(json!({"bufferView":view,"mimeType":"image/png"}));
            self.image_ids.insert(key, index);
            index
        };
        let wrap = |mode| match mode {
            Wrap::Clamp => 33071,
            Wrap::Mirror => 33648,
            Wrap::Repeat => 10497,
        };
        let (s, t) = (wrap(map.wrap_u), wrap(map.wrap_v));
        let filter = match map.filter {
            Filter::Nearest => 9728,
            Filter::Linear => 9729,
        };
        let sampler = *self.sampler_ids.entry([s, t, filter]).or_insert_with(|| {
            self.samplers
                .push(json!({"wrapS":s,"wrapT":t,"magFilter":filter,"minFilter":filter}));
            self.samplers.len() - 1
        });
        let index = *self
            .texture_ids
            .entry((source, sampler))
            .or_insert_with(|| {
                self.textures
                    .push(json!({"source":source,"sampler":sampler}));
                self.textures.len() - 1
            });
        let mut info = json!({"index":index});
        if map.transform != Affine2::IDENTITY {
            self.extensions.insert("KHR_texture_transform".into());
            info["extensions"] = json!({"KHR_texture_transform":uv_transform(map.transform)?});
        }
        Ok(info)
    }

    pub fn insert(
        &mut self,
        m: &Material,
        textures: Option<&TextureSet>,
        data: &mut Buffers,
    ) -> Result<usize, ExportError> {
        let strength = m.emission.max_element().max(1.0);
        let mut value = json!({
            "pbrMetallicRoughness":{
                "baseColorFactor":m.albedo.extend(m.opacity).to_array(),
                "metallicFactor":m.metallic,
                "roughnessFactor":m.roughness
            },
            "emissiveFactor":(m.emission/strength).to_array(),
            "doubleSided":m.transmission==0.0,
        });
        match m.alpha_mode {
            AlphaMode::Opaque => {} // The glTF default. Preserve even an unused alpha factor.
            AlphaMode::Blend => value["alphaMode"] = json!("BLEND"),
            AlphaMode::Mask { cutoff } => {
                value["alphaMode"] = json!("MASK");
                value["alphaCutoff"] = json!(cutoff);
            }
        }
        let mut extensions = serde_json::Map::new();
        if strength > 1.0 {
            extensions.insert(
                "KHR_materials_emissive_strength".into(),
                json!({"emissiveStrength":strength}),
            );
        }
        if m.base_ior != 1.5 {
            extensions.insert("KHR_materials_ior".into(), json!({"ior":m.base_ior}));
        }
        if m.clearcoat > 0.0 {
            extensions.insert(
                "KHR_materials_clearcoat".into(),
                json!({"clearcoatFactor":m.clearcoat,"clearcoatRoughnessFactor":m.coat_roughness}),
            );
        }
        if let Some(film) = m.iridescence {
            let mut extension = json!({
                "iridescenceFactor": film.factor,
                "iridescenceIor": film.ior,
                "iridescenceThicknessMinimum": film.minimum_nm,
                "iridescenceThicknessMaximum": film.maximum_nm,
            });
            if let Some(map) = textures.and_then(TextureSet::iridescence_texture) {
                extension["iridescenceTexture"] = self.texture(map, data)?;
            }
            if let Some(map) = textures.and_then(TextureSet::iridescence_thickness_texture) {
                extension["iridescenceThicknessTexture"] = self.texture(map, data)?;
            }
            extensions.insert("KHR_materials_iridescence".into(), extension);
        }
        let mut transmission = json!({"transmissionFactor":m.transmission});
        let thickness = textures.and_then(TextureSet::thickness);
        if let Some(maps) = textures {
            if let Some(map) = &maps.base_color {
                value["pbrMetallicRoughness"]["baseColorTexture"] = self.texture(map, data)?;
            }
            if let Some(map) = &maps.metallic_roughness {
                value["pbrMetallicRoughness"]["metallicRoughnessTexture"] =
                    self.texture(map, data)?;
            }
            if let Some(map) = &maps.emission {
                value["emissiveTexture"] = self.texture(map, data)?;
            }
            if let Some(map) = &maps.normal {
                let mut normal = self.texture(map, data)?;
                normal["scale"] = json!(maps.normal_scale);
                value["normalTexture"] = normal;
            }
            if let Some(map) = maps.transmission_texture() {
                transmission["transmissionTexture"] = self.texture(map, data)?;
            }
        }
        if m.transmission > 0.0
            || transmission.get("transmissionTexture").is_some()
            || thickness.is_some()
            || m.absorption != Vec3::ZERO
        {
            extensions.insert("KHR_materials_transmission".into(), transmission);
        }
        let dispersive = m.transmission > 0. && m.base_ior > 1. && m.abbe > 0.;
        if dispersive {
            extensions.insert(
                "KHR_materials_dispersion".into(),
                json!({"dispersion":20. / m.abbe}),
            );
        }
        if thickness.is_some() || m.absorption != Vec3::ZERO || dispersive {
            let mut volume = json!({"thicknessFactor":thickness.map_or(1.,|t|t.factor)});
            if let Some(t) = thickness {
                volume["thicknessTexture"] = self.texture(&t.map, data)?;
            }
            if let Some(authored) = thickness.and_then(|t| t.source)
                && authored.absorption == m.absorption
            {
                if authored.distance.is_finite() {
                    volume["attenuationDistance"] = json!(authored.distance);
                }
                volume["attenuationColor"] = json!(authored.color);
            } else if m.absorption != Vec3::ZERO {
                // Use approximately one optical depth to keep exp() well conditioned.
                let d = m
                    .absorption
                    .max_element()
                    .recip()
                    .clamp(f32::MIN_POSITIVE, f32::MAX);
                volume["attenuationDistance"] = json!(d);
                volume["attenuationColor"] = json!(m.transmittance(d).to_array());
            }
            extensions.insert("KHR_materials_volume".into(), volume);
        }
        if !extensions.is_empty() {
            for key in extensions.keys() {
                self.extensions.insert(key.clone());
            }
            value["extensions"] = Value::Object(extensions);
        }
        if m.anisotropy != 0.
            || m.subsurface != 0.
            || m.scattering != 0.
            || m.phase_g != 0.
            || m.coat_ior != 1.5
        {
            value["extras"] = json!({"ironshot":{
                "anisotropy":m.anisotropy,"tangent":m.tangent.to_array(),
                "subsurface":m.subsurface,"scattering":m.scattering,"phaseG":m.phase_g,"coatIOR":m.coat_ior
            }});
        }
        Ok(*self.material_ids.entry(value).or_insert_with_key(|v| {
            self.records.push(v.clone());
            self.records.len() - 1
        }))
    }

    pub fn finish(self, doc: &mut Value) {
        doc["materials"] = Value::Array(self.records);
        if !self.images.is_empty() {
            doc["images"] = Value::Array(self.images);
            doc["textures"] = Value::Array(self.textures);
            doc["samplers"] = Value::Array(self.samplers);
        }
        if !self.extensions.is_empty() {
            doc["extensionsUsed"] = json!(self.extensions);
        }
    }
}

// KHR_texture_transform applies scale first, then rotation and translation.
// Keep signs for mirrored UVs and allow a zero scale on either axis.
fn uv_transform(transform: Affine2) -> Result<Value, ExportError> {
    let (x, y) = (transform.matrix2.x_axis, transform.matrix2.y_axis);
    let axis = x
        .try_normalize()
        .or_else(|| (-y.perp()).try_normalize())
        .unwrap_or(Vec2::X);
    let scale = Vec2::new(x.dot(axis), y.dot(axis.perp()));
    if !scale.is_finite() || y.dot(axis).abs() > 1e-5 * y.length() {
        return Err(ExportError::UvTransform);
    }
    Ok(
        json!({"scale":scale.to_array(),"rotation":axis.y.atan2(axis.x),"offset":transform.translation.to_array()}),
    )
}

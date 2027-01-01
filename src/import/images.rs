//! Per-document image decoding and glTF sampler conversion. WebAssembly
//! allows 4096 pixels per side and 64 MiB of RGBA8 storage in total. Native
//! builds allow 8192 pixels per side and 512 MiB in total.
use std::{borrow::Cow, collections::HashMap, io::Cursor, path::Path, sync::Arc};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use glam::{Affine2, Vec2};
use gltf::{
    image::Source,
    texture::{Info, MagFilter, WrappingMode},
};
use image::{ImageDecoder, ImageFormat, ImageReader, Limits};

use super::{
    ImportError::{self, Invalid},
    buffers,
    uv::{Channels, SourceMaps},
};
use crate::texture::{Filter, Texture, TextureMap, TextureSet, Wrap};

const WEB: bool = cfg!(target_arch = "wasm32");
const MAX_EDGE: u32 = if WEB { 4096 } else { 8192 };
const MAX_ENCODED: usize = if WEB { 32 << 20 } else { 128 << 20 };
pub(super) const RGBA_BUDGET: u64 = if WEB { 64 << 20 } else { 512 << 20 };
const TOO_LARGE: ImportError = Invalid("glTF texture budget exceeded");

/// Share image bytes between different maps and samplers, and complete
/// texture sets between nodes referencing the same glTF material.
pub(super) struct Maps<'a> {
    pub clip: Option<usize>,
    buffers: &'a [Vec<u8>],
    root: Option<&'a Path>,
    images: HashMap<usize, Texture>,
    materials: HashMap<usize, SourceMaps>,
    remaining: u64,
}

impl<'a> Maps<'a> {
    pub fn new(buffers: &'a [Vec<u8>], root: Option<&'a Path>) -> Self {
        Self {
            clip: None,
            buffers,
            root,
            images: HashMap::new(),
            materials: HashMap::new(),
            remaining: RGBA_BUDGET,
        }
    }

    pub fn buffers(&self) -> &'a [Vec<u8>] {
        self.buffers
    }

    pub fn get(
        &mut self,
        document: &gltf::Document,
        material: &gltf::Material<'_>,
        surfaces: &mut [super::materials::Surface],
    ) -> Result<SourceMaps, ImportError> {
        let Some(index) = material.index() else {
            return Ok(SourceMaps::default());
        };
        if let Some(cached) = self.materials.get(&index) {
            return Ok(cached.clone());
        }
        let surface = &mut surfaces[index];
        if let Some(graph) = surface.shader.take() {
            // Both the factors and every sampler replace the fallback. No
            // fallback image I/O, UV selection or normal transform survives.
            let error = |message| ImportError::Shader {
                material: index,
                message,
            };
            let [width, height] = graph.size();
            let bytes = u64::from(width) * u64::from(height) * 4;
            let maximum = bytes.saturating_mul(graph.max_maps() as u64);
            if maximum > self.available() {
                return Err(error("baking would exceed the glTF texture budget".into()));
            }
            let (material, set) = graph.bake().map_err(|e| error(e.to_string()))?;
            if !material.is_valid() || !set.is_valid() {
                return Err(error("invalid baked material".into()));
            }
            surface.material = material;
            let animated = graph
                .animation()
                .filter(|&(clip, _)| self.clip == Some(clip));
            let animated_uv = animated.is_some() && graph.uses_uv();
            // An animation can begin on a constant swatch and later need
            // every linked plane. Reserve its largest pose up front.
            let maps = self.baked_maps(set, animated_uv, maximum)?;
            if let Some((_, duration)) = animated {
                surface.animated = Some(Arc::new(super::shader_motion::Program::new(
                    index,
                    graph,
                    duration,
                    material,
                    maps.maps.clone(),
                )));
            }
            self.materials.insert(index, maps.clone());
            return Ok(maps);
        }
        let pbr = material.pbr_metallic_roughness();
        let normal = material.normal_texture();
        let normal_transform = surface.normal;
        let mut channels = Channels::default();
        let mut set = TextureSet {
            base_color: self.info(pbr.base_color_texture(), &mut channels.base)?,
            metallic_roughness: self.info(pbr.metallic_roughness_texture(), &mut channels.metal)?,
            emission: self.info(material.emissive_texture(), &mut channels.emission)?,
            transmission: self.info(
                material
                    .transmission()
                    .and_then(|t| t.transmission_texture()),
                &mut channels.transmission,
            )?,
            normal_scale: normal.as_ref().map_or(1.0, |n| n.scale()),
            normal: normal
                .map(|n| {
                    channels.normal = Some(normal_transform.set.unwrap_or(n.tex_coord()));
                    let mut map = self.map(n.texture())?;
                    map.transform = normal_transform.affine;
                    Ok::<_, ImportError>(map)
                })
                .transpose()?,
        };
        if let Some(volume) = material.volume()
            && let Some(map) = self.info(volume.thickness_texture(), &mut channels.thickness)?
        {
            set.attach_thickness(crate::texture::Thickness {
                map,
                factor: volume.thickness_factor(),
                source: Some(crate::texture::Attenuation {
                    distance: volume.attenuation_distance(),
                    color: volume.attenuation_color(),
                    absorption: super::materials::absorption(material)?,
                }),
            });
        }
        if surface.intensity.is_some() || surface.film.is_some() {
            let mut load = |info: super::materials::FilmMap| {
                let source = document
                    .textures()
                    .nth(info.index)
                    .ok_or(Invalid("missing film texture"))?;
                let mut map = self.map(source)?;
                map.transform = info.affine;
                Ok::<_, ImportError>(map)
            };
            channels.intensity = surface.intensity.map(|i| i.channel);
            channels.film = surface.film.map(|i| i.channel);
            set = set.with_iridescence_textures(
                surface.intensity.map(&mut load).transpose()?,
                surface.film.map(load).transpose()?,
            );
        }
        if !set.is_valid() {
            return Err(Invalid("invalid glTF texture parameters"));
        }
        let maps = SourceMaps {
            maps: (!set.is_empty()).then(|| Arc::new(set)),
            channels,
            animated_uv: false,
        };
        self.materials.insert(index, maps.clone());
        Ok(maps)
    }

    // Charge the actual output, since constant channels can fold into
    // factors. Such channels do not require a TEXCOORD_0 attribute.
    fn baked_maps(
        &mut self,
        set: TextureSet,
        animated_uv: bool,
        maximum: u64,
    ) -> Result<SourceMaps, ImportError> {
        let mut bytes = 0_u64;
        let mut uv = |map: Option<&TextureMap>| {
            map.map(|map| {
                bytes += map.texture.rgba().len() as u64;
                0
            })
        };
        let channels = Channels {
            base: uv(set.base_color.as_ref()),
            metal: uv(set.metallic_roughness.as_ref()),
            emission: uv(set.emission.as_ref()),
            normal: uv(set.normal.as_ref()),
            transmission: uv(set.transmission_texture()),
            thickness: uv(set.thickness_texture()),
            intensity: uv(set.iridescence_texture()),
            film: uv(set.iridescence_thickness_texture()),
        };
        self.reserve(if animated_uv {
            maximum.max(bytes)
        } else {
            bytes
        })?;
        Ok(SourceMaps {
            maps: (!set.is_empty()).then(|| Arc::new(set)),
            channels,
            animated_uv,
        })
    }

    fn info(
        &mut self,
        info: Option<Info<'_>>,
        channel: &mut Option<u32>,
    ) -> Result<Option<TextureMap>, ImportError> {
        let Some(info) = info else { return Ok(None) };
        let transform = info.texture_transform();
        *channel = Some(
            transform
                .as_ref()
                .and_then(|t| t.tex_coord())
                .unwrap_or(info.tex_coord()),
        );
        let mut map = self.map(info.texture())?;
        if let Some(t) = transform {
            map.transform = Affine2::from_scale_angle_translation(
                Vec2::from_array(t.scale()),
                t.rotation(),
                Vec2::from_array(t.offset()),
            );
        }
        Ok(Some(map))
    }

    fn map(&mut self, src: gltf::Texture<'_>) -> Result<TextureMap, ImportError> {
        let image = src.source();
        let index = image.index();
        let texture = if let Some(t) = self.images.get(&index) {
            t.clone()
        } else {
            let texture = self.decode(image.source())?;
            self.images.insert(index, texture.clone());
            texture
        };
        let sampler = src.sampler();
        let wrap = |mode| match mode {
            WrappingMode::ClampToEdge => Wrap::Clamp,
            WrappingMode::Repeat => Wrap::Repeat,
            WrappingMode::MirroredRepeat => Wrap::Mirror,
        };
        Ok(TextureMap {
            wrap_u: wrap(sampler.wrap_s()),
            wrap_v: wrap(sampler.wrap_t()),
            // Ray hits have no screen-space derivatives. Use the level-zero
            // magnification filter for both CPU passes.
            filter: if sampler.mag_filter() == Some(MagFilter::Nearest) {
                Filter::Nearest
            } else {
                Filter::Linear
            },
            ..TextureMap::new(texture)
        })
    }

    pub fn available(&self) -> u64 {
        self.remaining
    }

    pub fn reserve(&mut self, bytes: u64) -> Result<(), ImportError> {
        self.remaining = self.remaining.checked_sub(bytes).ok_or(TOO_LARGE)?;
        Ok(())
    }

    fn decode(&mut self, source: Source<'_>) -> Result<Texture, ImportError> {
        let (bytes, mime) = match source {
            Source::View { view, mime_type } => {
                let start = view.offset();
                let end = start.checked_add(view.length()).ok_or(TOO_LARGE)?;
                let slice = self.buffers[view.buffer().index()]
                    .get(start..end)
                    .ok_or(Invalid("glTF image exceeds buffer view"))?;
                (Cow::Borrowed(slice), Some(mime_type))
            }
            Source::Uri { uri, mime_type }
                if uri
                    .get(..5)
                    .is_some_and(|s| s.eq_ignore_ascii_case("data:")) =>
            {
                let (header, data) = uri
                    .split_once(',')
                    .ok_or(Invalid("malformed image data URI"))?;
                let (media, encoding) = header[5..]
                    .rsplit_once(';')
                    .ok_or(Invalid("missing image encoding"))?;
                if !encoding.eq_ignore_ascii_case("base64") {
                    return Err(Invalid("glTF image must use base64"));
                }
                if data.len() > MAX_ENCODED.div_ceil(3) * 4 {
                    return Err(TOO_LARGE);
                }
                let bytes = STANDARD
                    .decode(data)
                    .map_err(|_| Invalid("invalid base64 image"))?;
                (Cow::Owned(bytes), mime_type.or(Some(media)))
            }
            Source::Uri { uri, mime_type } => {
                let path = buffers::relative_path(uri)?;
                let root = self
                    .root
                    .ok_or(Invalid("embed glTF textures as data URIs or in a GLB"))?;
                (
                    Cow::Owned(buffers::read(root, &path, MAX_ENCODED + 1)?),
                    mime_type,
                )
            }
        };
        if bytes.len() > MAX_ENCODED {
            return Err(TOO_LARGE);
        }
        let format = image::guess_format(&bytes)?;
        if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg)
            || mime.is_some_and(|s| !s.eq_ignore_ascii_case(format.to_mime_type()))
        {
            return Err(Invalid(
                "expected glTF PNG or JPEG matching the declared image type",
            ));
        }
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_EDGE);
        limits.max_image_height = Some(MAX_EDGE);
        limits.max_alloc = Some(if WEB { 128 << 20 } else { 512 << 20 });
        let mut reader = ImageReader::with_format(Cursor::new(&*bytes), format);
        reader.limits(limits);
        let decoder = reader.into_decoder()?;
        let (width, height) = decoder.dimensions();
        // Check the final RGBA footprint before allocating pixels. A compact
        // indexed PNG can expand to much more than its compressed byte size.
        let cost = u64::from(width) * u64::from(height) * 4;
        self.reserve(cost)?;
        let rgba = image::DynamicImage::from_decoder(decoder)?.into_rgba8();
        Texture::from_rgba8(width, height, rgba.into_raw())
            .map_err(|_| Invalid("invalid glTF image dimensions"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_budget_counts_decoded_rgba_even_for_grayscale_input() {
        let mut bytes = Cursor::new(Vec::new());
        image::GrayImage::new(2, 1)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let uri = format!(
            "data:image/png;base64,{}",
            STANDARD.encode(bytes.into_inner())
        );
        let source = Source::Uri {
            uri: &uri,
            mime_type: None,
        };
        let mut maps = Maps::new(&[], None);
        maps.remaining = 12;
        assert_eq!(maps.decode(source.clone()).unwrap().rgba().len(), 8);
        assert_eq!(maps.remaining, 4);
        assert!(matches!(
            maps.decode(source),
            Err(Invalid("glTF texture budget exceeded"))
        ));
    }
}

//! Parse extensions once per glTF material. Objects without a material
//! use the metallic white glTF defaults, independent of Ironshot presets.
use super::{
    ImportError::{self, Invalid, Property, UnsupportedExtension},
    Instance, Material,
};
use crate::shader::Graph;
use crate::shading::{AlphaMode, Iridescence};
use glam::{Affine2, Mat3, Vec2, Vec3};
use serde_json::Value;
use std::collections::HashSet;

const COAT: &str = "KHR_materials_clearcoat";
const ANISO: &str = "KHR_materials_anisotropy";
const SPECULAR: &str = "KHR_materials_specular";
const DISPERSION: &str = "KHR_materials_dispersion";
const IRIDESCENCE: &str = "KHR_materials_iridescence";
const VOLUME: &str = "KHR_materials_volume";
const TRANSFORM: &str = "KHR_texture_transform";
const VARIANTS: &str = "KHR_materials_variants";

#[derive(Clone, Copy, Default)]
pub(super) struct NormalTransform {
    pub affine: Affine2,
    pub set: Option<u32>,
}

#[derive(Clone, Copy)]
pub(super) struct FilmMap {
    pub index: usize,
    pub channel: u32,
    pub affine: Affine2,
}

pub(super) struct Surface {
    pub material: Material,
    pub shader: Option<Box<Graph>>,
    pub animated: Option<std::sync::Arc<super::shader_motion::Program>>,
    pub rotation: Option<f32>,
    pub normal: NormalTransform,
    pub intensity: Option<FilmMap>,
    pub film: Option<FilmMap>,
}

impl Default for Surface {
    fn default() -> Self {
        Self {
            material: Material {
                albedo: Vec3::ONE,
                metallic: 1.,
                roughness: 1.,
                ..Default::default()
            },
            rotation: None,
            shader: None,
            animated: None,
            normal: NormalTransform::default(),
            intensity: None,
            film: None,
        }
    }
}

pub(super) fn requirements(names: Vec<String>) -> Result<HashSet<String>, ImportError> {
    let mut required = HashSet::new();
    for extension in names {
        if !matches!(
            extension.as_str(),
            COAT | ANISO
                | SPECULAR
                | DISPERSION
                | IRIDESCENCE
                | VOLUME
                | TRANSFORM
                | VARIANTS
                | "KHR_lights_punctual"
                | "KHR_materials_transmission"
                | "KHR_materials_ior"
                | "KHR_materials_emissive_strength"
        ) {
            return Err(UnsupportedExtension(extension));
        }
        required.insert(extension);
    }
    Ok(required)
}

// Resolve the chosen material before loading any resources. Unmapped
// primitives retain their own defaults. Each variant index may occur at
// most once on a primitive, independently of the other primitives.
pub(super) fn select_variant(
    root: &mut gltf::json::Root,
    selected: Option<usize>,
    required: &HashSet<String>,
) -> Result<(), ImportError> {
    let variants = root
        .extensions
        .as_ref()
        .and_then(|e| e.khr_materials_variants.as_ref());
    let available = variants.map_or(0, |v| v.variants.len());
    if available == 0 && (variants.is_some() || required.contains(VARIANTS)) {
        return Err(Invalid("missing glTF material variants"));
    }
    if let Some(requested) = selected
        && requested >= available
    {
        return Err(ImportError::Variant {
            requested,
            available,
        });
    }
    let mut seen = HashSet::new();
    for primitive in root.meshes.iter_mut().flat_map(|m| &mut m.primitives) {
        let Some(extension) = primitive
            .extensions
            .as_ref()
            .and_then(|e| e.khr_materials_variants.as_ref())
        else {
            continue;
        };
        if extension.mappings.is_empty()
            || primitive
                .material
                .is_some_and(|m| m.value() >= root.materials.len())
        {
            return Err(Invalid("invalid glTF variant mapping"));
        }
        seen.clear();
        for mapping in &extension.mappings {
            if mapping.material as usize >= root.materials.len() || mapping.variants.is_empty() {
                return Err(Invalid("invalid glTF variant material"));
            }
            for &index in &mapping.variants {
                if index as usize >= available || !seen.insert(index) {
                    return Err(Invalid("invalid or repeated glTF variant index"));
                }
                if Some(index as usize) == selected {
                    primitive.material = Some(gltf::json::Index::new(mapping.material));
                }
            }
        }
    }
    Ok(())
}

pub(super) struct Surfaces {
    pub entries: Vec<Surface>,
    pub image_bytes: u64,
}

pub(super) fn read(
    document: &gltf::Document,
    required: &HashSet<String>,
) -> Result<Surfaces, ImportError> {
    // Validate the whole document before spending time baking any graph.
    // Count each material once even when it occurs in many variants or nodes.
    let mut texels = 4_194_304_u64;
    let mut work = 250_000_000_u64;
    let mut image_bytes = 0_u64;
    let mut entries = Vec::with_capacity(document.materials().len());
    for (index, mat) in document.materials().enumerate() {
        let extras = mat
            .extras()
            .as_ref()
            .map(|raw| serde_json::from_str::<Value>(raw.get()))
            .transpose()
            .map_err(|_| Property("material.extras"))?;
        if let Some(value) = extras.as_ref().and_then(|v| v.get("ironshot_shader")) {
            let error = |message| ImportError::Shader {
                material: index,
                message,
            };
            let graph = Graph::from_json(value).map_err(|e| error(e.to_string()))?;
            if let Some((clip, _)) = graph.animation()
                && clip >= document.animations().len().max(1)
            {
                return Err(error(format!("animation clip {clip} does not exist")));
            }
            let [width, height] = graph.size();
            texels = texels
                .checked_sub(u64::from(width) * u64::from(height))
                .ok_or_else(|| error("document exceeds 4,194,304 shader texels".into()))?;
            work = work
                .checked_sub(graph.cost())
                .ok_or_else(|| error("document exceeds 250 million shader operations".into()))?;
            image_bytes =
                image_bytes.saturating_add((graph.image_pixels() as u64).saturating_mul(4));
            if image_bytes > super::images::RGBA_BUDGET {
                return Err(error("source images exceed glTF texture budget".into()));
            }
            entries.push(Surface {
                rotation: graph.rotation(),
                shader: Some(Box::new(graph)),
                ..Default::default()
            });
        } else {
            entries.push(decode(
                mat,
                required,
                document.textures().len(),
                extras.as_ref(),
            )?);
        }
    }
    if required.contains(ANISO) {
        for primitive in document.meshes().flat_map(|mesh| mesh.primitives()) {
            let material = primitive.material();
            if material
                .index()
                .is_some_and(|i| entries[i].shader.is_none() && entries[i].rotation.is_some())
                && material.normal_texture().is_none()
                && (primitive.get(&gltf::Semantic::Normals).is_none()
                    || primitive.get(&gltf::Semantic::Tangents).is_none())
            {
                return Err(Invalid(
                    "required glTF anisotropy needs NORMAL and TANGENT or a normal texture",
                ));
            }
        }
    }
    Ok(Surfaces {
        entries,
        image_bytes,
    })
}

fn scalar(
    ext: &Value,
    key: &'static str,
    default: f32,
    min: f64,
    max: f64,
) -> Result<f32, ImportError> {
    let Some(value) = ext.get(key) else {
        return Ok(default);
    };
    value
        .as_f64()
        .filter(|n| (min..=max).contains(n))
        .map(|n| n as f32)
        .ok_or(Property(key))
}

// gltf 1.4 exposes KHR_texture_transform on texture::Info, but not on
// normal textures. Use the same typed offset/scale/angle defaults here.
fn normal_transform(extension: &Value) -> Result<NormalTransform, ImportError> {
    if !extension.is_object() {
        return Err(Property(TRANSFORM));
    }
    let t: gltf::json::extensions::texture::TextureTransform =
        serde_json::from_value(extension.clone()).map_err(|_| Property(TRANSFORM))?;
    let affine = Affine2::from_scale_angle_translation(
        Vec2::from_array(t.scale.0),
        t.rotation.0,
        Vec2::from_array(t.offset.0),
    );
    if !affine.is_finite() {
        return Err(Property(TRANSFORM));
    }
    Ok(NormalTransform {
        affine,
        set: t.tex_coord,
    })
}

// gltf 1.4 exposes this extension as raw JSON. Resolve both textureInfo
// records here, including their indices on unused materials.
fn film_map(
    ext: &Value,
    key: &'static str,
    textures: usize,
) -> Result<Option<FilmMap>, ImportError> {
    let Some(info) = ext.get(key) else {
        return Ok(None);
    };
    let data: gltf::json::texture::Info =
        serde_json::from_value(info.clone()).map_err(|_| Property(key))?;
    let index = data.index.value();
    if !info.is_object() || index >= textures {
        return Err(Property(key));
    }
    let transform = info
        .get("extensions")
        .and_then(|extensions| extensions.get(TRANSFORM))
        .map(normal_transform)
        .transpose()?
        .unwrap_or_default();
    Ok(Some(FilmMap {
        index,
        channel: transform.set.unwrap_or(data.tex_coord),
        affine: transform.affine,
    }))
}

fn decode(
    mat: gltf::Material<'_>,
    required: &HashSet<String>,
    textures: usize,
    extras: Option<&Value>,
) -> Result<Surface, ImportError> {
    let pbr = mat.pbr_metallic_roughness();
    let [r, g, b, opacity] = pbr.base_color_factor();
    let alpha_mode = match mat.alpha_mode() {
        gltf::material::AlphaMode::Opaque => AlphaMode::Opaque,
        gltf::material::AlphaMode::Blend => AlphaMode::Blend,
        gltf::material::AlphaMode::Mask => AlphaMode::Mask {
            cutoff: mat.alpha_cutoff().unwrap_or(0.5),
        },
    };
    let mut material = Material {
        albedo: Vec3::new(r, g, b),
        opacity,
        alpha_mode,
        metallic: pbr.metallic_factor(),
        roughness: pbr.roughness_factor(),
        emission: Vec3::from_array(mat.emissive_factor()) * mat.emissive_strength().unwrap_or(1.),
        transmission: mat.transmission().map_or(0., |t| t.transmission_factor()),
        base_ior: mat.ior().unwrap_or(1.5),
        absorption: absorption(&mat)?,
        ..Default::default()
    };
    if !material.is_valid() {
        return Err(Invalid("invalid glTF material factors"));
    }
    let normal = if let Some(texture) = mat.normal_texture()
        && let Some(transform) = texture.extension_value(TRANSFORM)
    {
        normal_transform(transform)?
    } else {
        NormalTransform::default()
    };

    // The supplied map names are unsupported channels. Keep scalar factors
    // for optional extensions and reject required maps we cannot render.
    let extension =
        |name: &'static str, maps: &[&'static str]| -> Result<Option<&Value>, ImportError> {
            let Some(ext) = mat.extension_value(name) else {
                return Ok(None);
            };
            if !ext.is_object() {
                return Err(Property(name));
            }
            for &key in maps {
                if let Some(map) = ext.get(key) {
                    if !map.is_object() {
                        return Err(Property(key));
                    }
                    let info: gltf::json::texture::Info =
                        serde_json::from_value(map.clone()).map_err(|_| Property(key))?;
                    if info.index.value() >= textures {
                        return Err(Property(key));
                    }
                    if required.contains(name) {
                        return Err(UnsupportedExtension(format!("{name}.{key}")));
                    }
                }
            }
            Ok(Some(ext))
        };
    let mut intensity = None;
    let mut film = None;
    if let Some(ext) = extension(IRIDESCENCE, &[])? {
        if mat.extension_value("KHR_materials_unlit").is_some()
            || mat
                .extension_value("KHR_materials_pbrSpecularGlossiness")
                .is_some()
        {
            return Err(Invalid("incompatible glTF iridescence extensions"));
        }
        material.iridescence = Some(Iridescence {
            factor: scalar(ext, "iridescenceFactor", 0., 0., 1.)?,
            ior: scalar(ext, "iridescenceIor", 1.3, 1., f32::MAX as f64)?,
            minimum_nm: scalar(
                ext,
                "iridescenceThicknessMinimum",
                100.,
                0.,
                f32::MAX as f64,
            )?,
            maximum_nm: scalar(
                ext,
                "iridescenceThicknessMaximum",
                400.,
                0.,
                f32::MAX as f64,
            )?,
        });
        intensity = film_map(ext, "iridescenceTexture", textures)?;
        film = film_map(ext, "iridescenceThicknessTexture", textures)?;
    }
    if let Some(coat) = extension(
        COAT,
        &[
            "clearcoatTexture",
            "clearcoatRoughnessTexture",
            "clearcoatNormalTexture",
        ],
    )? {
        material.clearcoat = scalar(coat, "clearcoatFactor", 0., 0., 1.)?;
        material.coat_roughness = scalar(coat, "clearcoatRoughnessFactor", 0., 0., 1.)?;
    }
    let mut rotation = None;
    if let Some(aniso) = extension(ANISO, &["anisotropyTexture"])? {
        material.anisotropy = scalar(aniso, "anisotropyStrength", 0., 0., 1.)?;
        let angle = scalar(
            aniso,
            "anisotropyRotation",
            0.,
            f32::MIN as f64,
            f32::MAX as f64,
        )?;
        rotation = (material.anisotropy > 0.).then_some(angle);
    }
    if let Some(spec) = extension(SPECULAR, &["specularTexture", "specularColorTexture"])? {
        apply_specular(&mut material, spec, required.contains(SPECULAR))?;
    }
    if let Some(d) = extension(DISPERSION, &[])? {
        let dispersion = scalar(d, "dispersion", 0., 0., f32::MAX as f64)?;
        if dispersion > 0. && material.transmission > 0. && material.base_ior > 1. {
            let abbe = 20. / dispersion;
            if abbe <= 1e30 {
                material.abbe = abbe;
            }
            if !material.is_valid() {
                return Err(Property("dispersion"));
            }
        }
    }
    if let Some(extras) = extras {
        read_extras(&mut material, extras, mat.extension_value(ANISO).is_none())?;
    }
    Ok(Surface {
        material,
        shader: None,
        animated: None,
        rotation,
        normal,
        intensity,
        film,
    })
}

// Preserve the world-space tangent and nonstandard scattering controls
// written by our GLB exporter. Standard anisotropy takes precedence.
fn read_extras(m: &mut Material, value: &Value, read_axis: bool) -> Result<(), ImportError> {
    let Some(data) = value.get("ironshot").filter(|v| v.is_object()) else {
        return Ok(());
    };
    if read_axis {
        m.anisotropy = scalar(data, "anisotropy", m.anisotropy, -1., 1.)?;
        if let Some(v) = data.get("tangent") {
            m.tangent = Vec3::from_array(
                serde_json::from_value(v.clone()).map_err(|_| Property("tangent"))?,
            );
        }
    }
    m.subsurface = scalar(data, "subsurface", m.subsurface, 0., 1.)?;
    m.scattering = scalar(data, "scattering", m.scattering, 0., f32::MAX as f64)?;
    m.phase_g = scalar(data, "phaseG", m.phase_g, -1., 1.)?;
    m.coat_ior = scalar(data, "coatIOR", m.coat_ior, 1., f32::MAX as f64)?;
    if !m.is_valid() {
        return Err(Property("extras.ironshot"));
    }
    Ok(())
}

// KHR_materials_volume attenuation distance is in world units. For a closed
// volume the tracer measures the path length directly, so it needs no
// screen-space thickness approximation. A thickness of zero is thin-walled.
pub(super) fn absorption(material: &gltf::Material<'_>) -> Result<Vec3, ImportError> {
    let Some(volume) = material.volume() else {
        return Ok(Vec3::ZERO);
    };
    let thickness = volume.thickness_factor();
    let distance = volume.attenuation_distance();
    let color = volume.attenuation_color();
    if !thickness.is_finite()
        || thickness < 0.0
        || distance.is_nan()
        || distance <= 0.0
        || color.iter().any(|c| !(0.0..=1.0).contains(c))
    {
        return Err(Invalid("invalid glTF volume attenuation"));
    }
    if thickness == 0.0 || distance.is_infinite() {
        return Ok(Vec3::ZERO);
    }
    // A black channel denotes complete absorption. Use a finite coefficient
    // so a zero-length segment never evaluates infinity times zero.
    Ok(Vec3::from_array(
        color.map(|c| -c.max(f32::MIN_POSITIVE).ln() / distance),
    ))
}

// Ironshot uses one scalar IOR for both dielectric reflection and bending.
// Match normal-incidence reflectance on opaque materials. Never change
// refraction to approximate an independently adjustable reflection.
fn apply_specular(material: &mut Material, ext: &Value, required: bool) -> Result<(), ImportError> {
    let strength = scalar(ext, "specularFactor", 1., 0., 1.)?;
    let mut tint = Vec3::ONE;
    if let Some(rgb) = ext.get("specularColorFactor") {
        let values: [f32; 3] =
            serde_json::from_value(rgb.clone()).map_err(|_| Property("specularColorFactor"))?;
        tint = Vec3::from_array(values);
        if !tint.is_finite() || tint.min_element() < 0. {
            return Err(Property("specularColorFactor"));
        }
    }
    if strength == 1. && tint == Vec3::ONE {
        return Ok(());
    }
    if material.transmission > 0. {
        if required {
            return Err(UnsupportedExtension(format!(
                "{SPECULAR} on a transmissive material"
            )));
        }
        return Ok(());
    }
    if required && tint.min_element() != tint.max_element() {
        return Err(UnsupportedExtension(format!(
            "{SPECULAR}.specularColorFactor (colored reflection)"
        )));
    }
    let n = material.base_ior;
    let f0 = ((n - 1.) / (n + 1.)).powi(2);
    let rgb = (f0 * tint).min(Vec3::ONE) * strength;
    // Preserve luminance for optional tinted reflections. A perfect
    // reflector approaches infinite IOR, so use the largest root below one.
    let root = rgb
        .dot(Vec3::new(0.2126, 0.7152, 0.0722))
        .sqrt()
        .min(1f32.next_down());
    material.base_ior = (1. + root) / (1. - root);
    Ok(())
}

/// The material exposes one world-space stretch axis per primitive. Use
/// the first usable tangent frame as its reference, including UV handedness.
/// Evaluate this again after node animation and mesh deformation.
pub(super) fn orient(part: &mut Instance, angle: f32) {
    let mesh = &part.mesh;
    let linear = Mat3::from_mat4(part.transform);
    let det = linear.determinant();
    if det == 0. || !det.is_finite() {
        return;
    }
    let normals = linear.inverse().transpose();
    let mirror = det.signum();
    let (s, c) = angle.sin_cos();
    let axis = mesh.indices().iter().find_map(|tri| {
        let [i, j, k] = tri.map(|n| n as usize);
        let [a, b, d] = [i, j, k].map(|index| mesh.positions()[index]);
        let ab = linear * (b - a);
        let ac = linear * (d - a);
        let n = mesh
            .normals()
            .and_then(|ns| (normals * ns[i]).try_normalize())
            .or_else(|| (ab.cross(ac) * mirror).try_normalize())?;
        let (u, v) = if let Some(tangents) = mesh.tangents() {
            let t = linear * tangents[i].truncate();
            (t, n.cross(t) * tangents[i].w * mirror)
        } else {
            let uv = mesh.uvs()?;
            let x = uv[j] - uv[i];
            let y = uv[k] - uv[i];
            let det = x.perp_dot(y);
            if !det.is_finite() || det == 0. {
                return None;
            }
            (
                (ab * y.y - ac * x.y) * det.signum(),
                (ac * x.x - ab * y.x) * det.signum(),
            )
        };
        let tangent = (u - n * n.dot(u)).try_normalize()?;
        let side = n.cross(tangent);
        Some(c * tangent + s * side * side.dot(v).signum())
    });
    part.material.tangent = axis.unwrap_or_else(|| {
        (linear * Vec3::new(c, s, 0.))
            .try_normalize()
            .unwrap_or(Vec3::X)
    });
}

//! CAD interchange. glTF keeps world transforms and shares meshes.
//! glTF supports PNG/JPEG material maps on independent UV sets, authored tangents,
//! transmission, IOR, volume absorption, dispersion, CPU iridescence,
//! clearcoat and approximate anisotropy and specular factors. Positive
//! volume thickness enables attenuation over the measured path length.
//! Both path tracers modulate
//! absorption by the green channel of a volume thickness map at entry.
//! Base-color alpha, vertex colors, masks and blended surfaces use linear
//! coverage. Both loaders evaluate rest weights and skins.
//! Use [load_animated] for node transforms, joint motion and morph weights.
//! It also samples shader animation. A document with no glTF animation
//! channels can expose one material-only clip at index zero.
//! [GltfOptions] selects a scene and exposes its cameras. Imported directional,
//! point and spot lights follow their node transforms when seeking a clip.
//! Morph deltas can be dense or sparse. Other accessors must be dense.
//! A primitive supports up to 1024 morph targets and eight joint sets.
//! The cumulative geometry and animation allocation budget is 384 MiB
//! for WebAssembly and 512 MiB for native builds, separate from images.
//! Mixed UV sets are reduced to one render channel. Affine relations use
//! sampler transforms. Other layouts are resampled into padded face atlases.
//! A material's `extras.ironshot_shader` replaces its glTF fallback finish.
//! Graph maps use TEXCOORD_0 and share a document limit of 4,194,304 texels
//! and 250 million estimated operations. Only selected finishes are baked.

mod budget;
mod buffers;
mod deform;
mod images;
mod materials;
mod motion;
mod obj;
mod options;
mod rig;
mod scene;
mod shader_motion;
#[cfg(not(target_arch = "wasm32"))]
pub mod step;
mod stl;
mod uv;

use crate::{Instance, Material, Mesh, MeshError, Scene};
use std::{fs, path::Path};
use thiserror::Error;

pub use motion::{Motion, gltf_animated, load_animated};
pub use obj::obj;
pub use options::{GltfOptions, GltfScene};
pub use rig::GltfCamera;
pub use shader_motion::has_material_animation;
pub use stl::stl;

#[derive(Debug, Error)]
pub enum ImportError {
    #[cfg(not(target_arch = "wasm32"))]
    #[error(transparent)]
    Step(#[from] step::StepError),
    #[error("expected GLB, glTF, OBJ, STL or (on native builds) STEP")]
    Format,
    #[error("invalid OBJ geometry at line {0}")]
    Obj(usize),
    #[error("could not read model or buffer: {0}")]
    Io(#[from] std::io::Error),
    #[error("glTF parse error: {0}")]
    Gltf(#[from] gltf::Error),
    #[error("unsupported required glTF extension or property: {0}")]
    UnsupportedExtension(String),
    #[error("invalid glTF material property: {0}")]
    Property(&'static str),
    #[error("glTF material {material} extras.ironshot_shader: {message}")]
    Shader { material: usize, message: String },
    #[error("glTF texture needs TEXCOORD_{0}")]
    MissingUv(u32),
    #[error("glTF scene {requested} does not exist ({available} scenes available)")]
    Scene { requested: usize, available: usize },
    #[error("glTF material variant {requested} does not exist ({available} variants available)")]
    Variant { requested: usize, available: usize },
    #[error("glTF camera {requested} does not exist ({available} camera nodes available)")]
    Camera { requested: usize, available: usize },
    #[error("glTF clip {requested} does not exist ({available} clips available)")]
    Clip { requested: usize, available: usize },
    #[error("glTF texture decode failed: {0}")]
    Image(#[from] image::ImageError),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("glTF resource URI must point inside the model directory")]
    InvalidUri,
    #[error(transparent)]
    Mesh(#[from] MeshError),
}

/// Load GLB, glTF, OBJ, STL or native STEP. External glTF buffers and images are resolved
/// relative to the model directory. No network requests are made.
pub fn load(path: impl AsRef<Path>) -> Result<Scene, ImportError> {
    let path = path.as_ref();
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .ok_or(ImportError::Format)?;
    match ext.to_ascii_lowercase().as_str() {
        #[cfg(not(target_arch = "wasm32"))]
        "step" | "stp" => Ok(step::load(path)?),
        format @ ("stl" | "obj") => {
            let mesh = if format == "obj" {
                obj(&fs::read_to_string(path)?)?
            } else {
                stl(&fs::read(path)?)?
            };
            let mut scene = Scene::default();
            scene.push(Instance::new(mesh, Material::default()));
            Ok(scene)
        }
        "glb" | "gltf" => Ok(GltfOptions::default().load(path)?.scene),
        _ => Err(ImportError::Format),
    }
}

fn read_gltf(path: &Path) -> Result<Vec<u8>, ImportError> {
    use std::io::Read;
    let file = fs::File::open(path)?;
    if file.metadata()?.len() > budget::SOURCE_LIMIT as u64 {
        return Err(ImportError::Invalid("glTF file is too large"));
    }
    let mut bytes = Vec::new();
    file.take(budget::SOURCE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Read the default (or first) scene of a self-contained GLB or glTF
/// from memory. This function never resolves external resources.
pub fn gltf_scene(bytes: &[u8]) -> Result<Scene, ImportError> {
    Ok(GltfOptions::default().from_slice(bytes)?.scene)
}

/// Supply external geometry for a glTF scene directly from the host. The
/// callback receives a percent-decoded relative path and the declared byte
/// length. Images must be embedded in buffer views or base64 data URIs.
pub fn gltf_scene_with_buffers(
    bytes: &[u8],
    external: impl FnMut(&str, usize) -> Result<Vec<u8>, ImportError>,
) -> Result<Scene, ImportError> {
    Ok(GltfOptions::default()
        .from_slice_with_buffers(bytes, external)?
        .scene)
}

struct Parsed {
    document: gltf::Document,
    blob: Option<Vec<u8>>,
    surfaces: materials::Surfaces,
}

fn parse(bytes: &[u8], variant: Option<usize>) -> Result<Parsed, ImportError> {
    if bytes.len() > budget::SOURCE_LIMIT {
        return Err(ImportError::Invalid("glTF file is too large"));
    }
    // gltf 1.4 assumes the declared GLB length includes the 12-byte header
    // and the POSITION accessor exists when validating its min/max.
    if bytes.starts_with(b"glTF") {
        let length = bytes
            .get(8..12)
            .ok_or(ImportError::Invalid("truncated GLB header"))?;
        if u32::from_le_bytes(length.try_into().unwrap()) as usize != bytes.len() {
            return Err(ImportError::Invalid("inconsistent GLB length"));
        }
    }
    let gltf::Gltf { document, blob } = gltf::Gltf::from_slice_without_validation(bytes)?;
    let mut raw = document.into_json();
    if raw.nodes.len().max(raw.materials.len())
        > if cfg!(target_arch = "wasm32") {
            65_536
        } else {
            262_144
        }
        || raw.accessors.iter().any(|a| {
            a.count.0 > 16_777_216
                || a.sparse.as_ref().is_some_and(|s| {
                    s.count.0 == 0
                        || s.count.0 > a.count.0
                        || s.indices.byte_offset.0 > budget::SOURCE_LIMIT as u64
                        || s.values.byte_offset.0 > budget::SOURCE_LIMIT as u64
                })
                || a.byte_offset
                    .is_some_and(|o| o.0 > budget::SOURCE_LIMIT as u64)
        })
        || raw
            .buffers
            .iter()
            .any(|b| b.byte_length.0 > budget::SOURCE_LIMIT as u64)
        || raw.buffer_views.iter().any(|v| {
            v.byte_length.0 > budget::SOURCE_LIMIT as u64
                || v.byte_offset
                    .is_some_and(|o| o.0 > budget::SOURCE_LIMIT as u64)
        })
    {
        return Err(ImportError::Invalid(
            "glTF document exceeds geometry limits",
        ));
    }
    // Reject incompatible documents before any external resource resolution.
    if raw.asset.version != "2.0" {
        return Err(ImportError::Invalid("expected glTF 2.0"));
    }
    if raw.scenes.is_empty() {
        return Err(ImportError::Invalid("glTF has no scene"));
    }
    rig::validate(&raw)?;
    // gltf-json 1.4's extension allowlist omits volume and the material
    // extensions we interpret. Check our set before inspecting resources
    // that may only be meaningful to an unsupported decoder.
    let required = materials::requirements(std::mem::take(&mut raw.extensions_required))?;
    materials::select_variant(&mut raw, variant, &required)?;
    // Image::source assumes exactly one source and a MIME type for views.
    for image in &raw.images {
        if image.buffer_view.is_some() == image.uri.is_some()
            || (image.buffer_view.is_some() && image.mime_type.is_none())
        {
            return Err(ImportError::Invalid("invalid glTF image source"));
        }
    }
    for primitive in raw.meshes.iter().flat_map(|m| &m.primitives) {
        if primitive
            .attributes
            .values()
            .any(|index| index.value() >= raw.accessors.len())
        {
            return Err(ImportError::Invalid("glTF attribute index is out of range"));
        }
    }
    let document = gltf::Document::from_json(raw)?;
    let surfaces = materials::read(&document, &required)?;
    Ok(Parsed {
        document,
        blob,
        surfaces,
    })
}

#[cfg(test)]
mod tests;

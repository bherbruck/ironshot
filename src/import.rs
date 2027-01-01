//! CAD interchange. glTF keeps world transforms and shares meshes.
//! glTF supports PNG/JPEG material maps on TEXCOORD_0, authored tangents,
//! transmission, IOR and volume absorption. Positive thickness selects volume
//! attenuation over the actual traced distance. Thickness maps, vertex colors,
//! alpha and morph targets are ignored by the static loader. Use
//! [load_animated] for glTF node transform tracks. Skins and sparse
//! accessors are unsupported.

mod buffers;
mod images;
mod motion;
mod obj;
mod scene;
mod stl;

use crate::{Instance, Material, Mesh, MeshError, Scene};
use std::{fs, path::Path};
use thiserror::Error;

pub use motion::{Motion, gltf_animated, load_animated};
pub use obj::obj;
pub use stl::stl;

#[derive(Debug, Error)]
pub enum ImportError {
    #[error("expected a .glb, .gltf, .obj or .stl file")]
    Format,
    #[error("invalid OBJ geometry at line {0}")]
    Obj(usize),
    #[error("could not read model or buffer: {0}")]
    Io(#[from] std::io::Error),
    #[error("glTF parse error: {0}")]
    Gltf(#[from] gltf::Error),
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

/// Load a .glb, .gltf, .obj or .stl file. External glTF buffers and images are resolved
/// relative to the model directory. No network requests are made.
pub fn load(path: impl AsRef<Path>) -> Result<Scene, ImportError> {
    let path = path.as_ref();
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .ok_or(ImportError::Format)?;
    match ext.to_ascii_lowercase().as_str() {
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
        "glb" | "gltf" => {
            let doc = parse(&fs::read(path)?)?;
            let root = directory(path);
            scene::import(doc, |uri, len| buffers::read(root, uri, len), Some(root))
        }
        _ => Err(ImportError::Format),
    }
}

fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Read the default (or first) scene of a self-contained GLB or glTF
/// from memory. This function never resolves external resources.
pub fn gltf_scene(bytes: &[u8]) -> Result<Scene, ImportError> {
    gltf_scene_with_buffers(bytes, |_, _| {
        Err(ImportError::Invalid(
            "in-memory glTF must contain all buffers",
        ))
    })
}

/// Supply external geometry for a glTF scene directly from the host. The
/// callback receives a percent-decoded relative path and the declared byte
/// length. Images must be embedded in buffer views or base64 data URIs.
pub fn gltf_scene_with_buffers(
    bytes: &[u8],
    external: impl FnMut(&str, usize) -> Result<Vec<u8>, ImportError>,
) -> Result<Scene, ImportError> {
    scene::import(parse(bytes)?, external, None)
}

fn parse(bytes: &[u8]) -> Result<gltf::Gltf, ImportError> {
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
    let raw = document.into_json();
    // Reject incompatible documents before any external resource resolution.
    if raw.asset.version != "2.0" {
        return Err(ImportError::Invalid("expected glTF 2.0"));
    }
    if raw.scenes.is_empty() {
        return Err(ImportError::Invalid("glTF has no scene"));
    }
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
    Ok(gltf::Gltf {
        document: gltf::Document::from_json(raw)?,
        blob,
    })
}

#[cfg(test)]
mod tests;

//! Static binary glTF export of visible instances and their PBR surfaces.
use crate::Scene;

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(transparent)]
    Scene(#[from] crate::SceneError),
    #[error(
        "animation needs matching visible rigid instances with decomposable transforms, valid frame count and frame rate"
    )]
    Animation,
    #[error("the scene has no visible instances")]
    Empty,
    #[error("the scene exceeds the 32-bit GLB size limit")]
    TooLarge,
    #[error("cannot represent the supplied UV shear with KHR_texture_transform")]
    UvTransform,
    #[error("cannot bake part {0} into finite geometry")]
    Transform(u32),
    #[error("could not encode PNG: {0}")]
    Image(#[from] image::ImageError),
    #[error("could not encode glTF metadata: {0}")]
    Json(#[from] serde_json::Error),
    #[error("could not write GLB: {0}")]
    Glb(#[from] gltf::Error),
}

mod binary;
mod clip;
pub use clip::TransformClip;
mod materials;

use binary::Buffers;
use glam::Mat4;
use materials::Materials;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};

/// Encode the visible parts at their current pose. Geometry, materials and
/// texture pixels are shared where possible. Images are embedded as PNG.
///
/// Each root node is named `Ironshot {id}`. Its `extras.ironshot_id` carries
/// the original numeric part ID. Authored triangle labels are preserved in
/// primitive `extras.faceIds`. A GLB stores the current geometry and surface
/// parameters only. Lighting, cameras and motion tracks remain in the host.
/// World-space anisotropy and nonstandard scattering parameters use extras.
pub fn glb(scene: &Scene) -> Result<Vec<u8>, ExportError> {
    encode_scene(scene, None)
}

fn encode_scene(scene: &Scene, clip: Option<&TransformClip>) -> Result<Vec<u8>, ExportError> {
    scene.validate()?;
    let mut buffers = Buffers::default();
    let mut materials = Materials::default();
    let mut nodes = Vec::new();
    let mut meshes = Vec::new();
    let mut geometry = HashMap::new();
    let mut primitives = Vec::new();
    let mut bindings = HashMap::new();
    for part in scene.instances.iter().filter(|p| p.visible) {
        // A glTF mesh includes the material binding. Different finishes can
        // still share the same POSITION, NORMAL and index accessors.
        let material = materials.insert(part, &mut buffers)?;
        let bake = requires_baking(part.transform).then_some(part.transform);
        let key = (
            Arc::as_ptr(&part.mesh),
            bake.unwrap_or(Mat4::IDENTITY)
                .to_cols_array()
                .map(f32::to_bits),
        );
        let geometry_id = if let Some(&id) = geometry.get(&key) {
            id
        } else {
            let primitive = buffers.primitive(&part.mesh, bake, part.id)?;
            let id = primitives.len();
            primitives.push(primitive);
            geometry.insert(key, id);
            id
        };
        let mesh = *bindings.entry((geometry_id, material)).or_insert_with(|| {
            let mut primitive = primitives[geometry_id].clone();
            primitive["material"] = json!(material);
            meshes.push(json!({"primitives":[primitive]}));
            meshes.len() - 1
        });
        let mut node = json!({"name":format!("Ironshot {}",part.id),"mesh":mesh,"extras":{"ironshot_id":part.id}});
        if bake.is_none() && part.transform != Mat4::IDENTITY {
            node["matrix"] = json!(part.transform.to_cols_array());
        }
        nodes.push(node);
    }
    if nodes.is_empty() {
        return Err(ExportError::Empty);
    }
    let mut doc = json!({
        "asset":{"version":"2.0","generator":concat!("Ironshot ",env!("CARGO_PKG_VERSION"))},
        "scene":0,"scenes":[{"nodes":(0..nodes.len()).collect::<Vec<_>>()}],
        "buffers":[{"byteLength":buffers.bytes.len()}]
    });
    doc["nodes"] = Value::Array(nodes);
    if let Some(clip) = clip {
        clip.write(&mut doc, &mut buffers)?;
    }
    doc["buffers"][0]["byteLength"] = json!(buffers.bytes.len());
    doc["meshes"] = Value::Array(meshes);
    doc["accessors"] = Value::Array(buffers.accessors);
    doc["bufferViews"] = Value::Array(buffers.views);
    materials.finish(&mut doc);
    encode(&serde_json::to_vec(&doc)?, &buffers.bytes)
}

// glTF node matrices must decompose into TRS. Composing parent scales and
// child rotations can introduce shear. Bake that case into world vertices.
fn requires_baking(m: Mat4) -> bool {
    let [x, y, z] = [m.x_axis, m.y_axis, m.z_axis].map(|axis| axis.truncate().normalize());
    let dots = glam::Vec3::new(x.dot(y), y.dot(z), z.dot(x));
    !dots.is_finite() || dots.abs().max_element() > 1e-6
}

fn encode(json: &[u8], bin: &[u8]) -> Result<Vec<u8>, ExportError> {
    // Header, two chunk headers, then padded JSON and BIN. gltf-rs casts
    // lengths to u32 internally, so check the complete container first.
    let padded = |len: usize| len.checked_next_multiple_of(4).ok_or(ExportError::TooLarge);
    let length = padded(json.len())?
        .checked_add(padded(bin.len())?)
        .and_then(|n| n.checked_add(28))
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(ExportError::TooLarge)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(length as usize)
        .map_err(|_| ExportError::TooLarge)?;
    gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length,
        },
        json: json.into(),
        bin: Some(bin.into()),
    }
    .to_writer(&mut result)?;
    Ok(result)
}

#[cfg(test)]
mod tests;

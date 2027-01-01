//! Local, single-file import. Keep the browser's working set bounded even
//! when a small document reuses one dense mesh in many different nodes.
use crate::{Instance, Material, Scene, Studio, import};
use glam::Vec3;

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_PARTS: usize = 8192;
const MAX_TRIANGLES: usize = 500_000;
const MAX_VERTICES: usize = MAX_TRIANGLES * 3;
const COMPLEX: &str =
    "Simplify the model to at most 500,000 triangles, 1,500,000 vertices and 8,192 parts.";

#[cfg(test)]
fn load(name: &str, bytes: &[u8]) -> Result<Scene, String> {
    open(name, bytes).map(|(scene, _)| scene)
}

pub(super) fn open(name: &str, bytes: &[u8]) -> Result<(Scene, Option<import::Motion>), String> {
    let mut motion = None;
    if bytes.is_empty() {
        return Err("The model file is empty.".into());
    }
    if bytes.len() > MAX_BYTES {
        return Err("Choose a model no larger than 32 MiB.".into());
    }
    let extension = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    let mut scene = match extension.as_str() {
        "glb" | "gltf" => {
            if check_gltf(bytes)? {
                let (scene, clip) = import::gltf_animated(bytes, 0).map_err(|e| e.to_string())?;
                motion = Some(clip);
                scene
            } else {
                import::gltf_scene(bytes).map_err(|e| e.to_string())?
            }
        }
        "obj" | "stl" => {
            let mesh = if extension == "obj" {
                let text =
                    std::str::from_utf8(bytes).map_err(|_| "OBJ files must use UTF-8 text.")?;
                let text = text.trim_start_matches('\u{feff}');
                check_obj(text)?;
                import::obj(text)
            } else {
                if let Some(count) = bytes.get(80..84) {
                    let faces = u32::from_le_bytes(count.try_into().unwrap()) as usize;
                    if faces > MAX_TRIANGLES && faces.checked_mul(50) == Some(bytes.len() - 84) {
                        return Err(COMPLEX.into());
                    }
                }
                import::stl(bytes)
            }
            .map_err(|e| e.to_string())?;
            let mut scene = Scene::default();
            let steel = Material {
                albedo: Vec3::new(0.57, 0.65, 0.73),
                metallic: 0.72,
                roughness: 0.29,
                ..Default::default()
            };
            scene.push(Instance::new(mesh, steel));
            scene
        }
        _ => return Err("Choose a GLB, self-contained glTF, OBJ or STL file.".into()),
    };
    scene.lighting.background = Vec3::new(0.009, 0.015, 0.027);
    scene.lighting.ambient = Vec3::new(0.055, 0.064, 0.083);
    scene.lighting.studio = Some(Studio {
        intensity: 0.36,
        rotation: 0.0,
    });
    scene.validate().map_err(|e| e.to_string())?;
    let (lo, hi) = scene.bounds().ok_or("The model has no visible geometry.")?;
    let diagonal = (hi - lo).length();
    if !diagonal.is_finite() || diagonal == 0.0 {
        return Err("The model must have finite, nonzero dimensions.".into());
    }
    Ok((scene, motion))
}

// OBJ expands every face corner into a vertex, even for repeated indices.
fn check_obj(text: &str) -> Result<(), String> {
    let (mut points, mut corners, mut triangles) = (0, 0, 0);
    for line in text.lines() {
        let mut words = line
            .split('#')
            .next()
            .unwrap_or_default()
            .split_ascii_whitespace();
        match words.next() {
            Some("v" | "vn") => points += 1,
            Some("f") => {
                let count = words.count();
                corners += count;
                triangles += count.saturating_sub(2);
            }
            _ => continue,
        }
        if points > MAX_VERTICES * 2 || corners > MAX_VERTICES || triangles > MAX_TRIANGLES {
            return Err(COMPLEX.into());
        }
    }
    Ok(())
}

// Check expanded geometry before asking the shared importer to allocate it.
// Count every declared node, including nodes outside the default scene.
fn check_gltf(bytes: &[u8]) -> Result<bool, String> {
    use gltf::json::{Root, validation::Checked};
    let doc = if bytes.starts_with(b"glTF") {
        let word = bytes.get(8..12).ok_or("Incomplete GLB header.")?;
        if u32::from_le_bytes(word.try_into().unwrap()) as usize != bytes.len() {
            return Err("Incorrect GLB file length.".into());
        }
        let glb = gltf::binary::Glb::from_slice(bytes).map_err(|e| e.to_string())?;
        Root::from_slice(&glb.json)
    } else {
        Root::from_slice(bytes)
    }
    .map_err(|e| e.to_string())?;
    if doc.nodes.len() > MAX_PARTS * 4 {
        return Err(COMPLEX.into());
    }
    let mut remaining = MAX_BYTES as u64;
    for buffer in &doc.buffers {
        remaining = remaining
            .checked_sub(buffer.byte_length.0)
            .ok_or("glTF buffers exceed 32 MiB.")?;
        if let Some(uri) = &buffer.uri
            && !uri
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
        {
            return Err(
                "External glTF buffers are unavailable. Export as GLB or embed all buffers.".into(),
            );
        }
    }
    let mut parts = MAX_PARTS;
    let mut vertices = MAX_VERTICES as u64;
    let mut indices = MAX_TRIANGLES as u64 * 3;
    for mesh_id in doc.nodes.iter().filter_map(|n| n.mesh) {
        let mesh = doc
            .meshes
            .get(mesh_id.value())
            .ok_or("Invalid glTF mesh.")?;
        for primitive in &mesh.primitives {
            parts = parts.checked_sub(1).ok_or(COMPLEX)?;
            let pos = primitive
                .attributes
                .get(&Checked::Valid(gltf::Semantic::Positions))
                .ok_or("Missing glTF positions.")?;
            let index = primitive.indices.as_ref().unwrap_or(pos);
            let count = |i: usize| {
                doc.accessors
                    .get(i)
                    .map(|a| a.count.0)
                    .ok_or("Invalid glTF accessor.")
            };
            let points = count(pos.value())?;
            if let Some(normals) = primitive
                .attributes
                .get(&Checked::Valid(gltf::Semantic::Normals))
                && count(normals.value())? != points
            {
                return Err("Expected one glTF normal per vertex.".into());
            }
            vertices = vertices.checked_sub(points).ok_or(COMPLEX)?;
            indices = indices.checked_sub(count(index.value())?).ok_or(COMPLEX)?;
        }
    }
    // Repeated references to one accessor may expand into many decoded tracks.
    if let Some(clip) = doc.animations.first() {
        let mut entries = 1_000_000_u64;
        for sampler in &clip.samplers {
            for index in [sampler.input, sampler.output] {
                let accessor = doc
                    .accessors
                    .get(index.value())
                    .ok_or("Invalid animation accessor.")?;
                entries = entries
                    .checked_sub(accessor.count.0)
                    .ok_or("Animation exceeds one million input and output values.")?;
            }
        }
    }
    Ok(!doc.animations.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    #[test]
    fn plain_geometry_gets_steel_and_studio() {
        let obj = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3";
        let stl = b"solid A\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\n\
                    vertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid";
        for scene in [
            load("part.obj", obj).unwrap(),
            load("tower.V1.STL", stl).unwrap(),
        ] {
            assert_eq!(scene.instances.len(), 1);
            assert!(scene.instances[0].material.metallic > 0.5);
            assert!(scene.lighting.studio.is_some());
            assert!(scene.lighting.background.z < 0.04);
        }
    }

    const JSON: &str = r#"{
        "asset":{"version":"2.0"},
        "buffers":[{"byteLength":36}],
        "bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"componentType":5126,"type":"VEC3","count":3,"min":[0,0,0],"max":[1,1,0]}],
        "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,0,0,1]}}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
        "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}]
    }"#;

    #[test]
    fn inline_gltf_and_glb_keep_authored_color() {
        let bin: Vec<u8> = [0f32, 0., 0., 1., 0., 0., 0., 1., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let json = JSON.replacen(
            "\"byteLength\":36",
            &format!(
                "\"byteLength\":36,\"uri\":\"data:application/octet-stream;base64,{}\"",
                STANDARD.encode(&bin)
            ),
            1,
        );
        let glb = gltf::binary::Glb {
            header: gltf::binary::Header {
                magic: *b"glTF",
                version: 2,
                length: 0,
            },
            json: JSON.as_bytes().into(),
            bin: Some(bin.into()),
        }
        .to_vec()
        .unwrap();
        for scene in [
            load("part.gltf", json.as_bytes()).unwrap(),
            load("part.GLB", &glb).unwrap(),
        ] {
            assert_eq!(scene.instances[0].material.albedo, Vec3::X);
            assert!(scene.lighting.studio.is_some());
        }
    }

    #[test]
    fn first_clip_moves_the_mesh_with_a_fixed_camera() {
        let bin: Vec<_> = [
            0f32, 0., 0., 1., 0., 0., 0., 1., 0., 0., 1., 0., 0., 0., 4., 0., 0.,
        ]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
        let json = JSON.replace("\"byteLength\":36", "\"byteLength\":68")
            .replacen("\"byteLength\":68", &format!("\"byteLength\":68,\"uri\":\"data:application/octet-stream;base64,{}\"", STANDARD.encode(bin)), 1)
            .replace(r#"}],
        "materials""#, r#"},
        {"bufferView":0,"byteOffset":36,"componentType":5126,"type":"SCALAR","count":2,"min":[0],"max":[1]},
        {"bufferView":0,"byteOffset":44,"componentType":5126,"type":"VEC3","count":2}],
        "animations":[{"channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}],"samplers":[{"input":1,"output":2}]}],
        "materials""#);
        let mut shot = super::super::Shot::open("move.gltf", json.as_bytes()).unwrap();
        let view = super::super::View {
            aspect: 1.,
            yaw: 0.,
            pitch: 0.,
            zoom: 1.,
            ortho: false,
        };
        let camera = shot.sample(0., view);
        assert_eq!(shot.sample(0.5, view), camera);
        assert_eq!(shot.scene.instances[0].transform.w_axis.x, 2.);
        shot.sample(0., view);
        assert_eq!(shot.scene.instances[0].transform.w_axis.x, 0.);
    }

    #[test]
    fn budget_counts_each_placement_of_a_shared_mesh() {
        let repeated = JSON
            .replace("\"count\":3", "\"count\":900000")
            .replace("[{\"mesh\":0}]", "[{\"mesh\":0},{\"mesh\":0}]");
        assert_eq!(check_gltf(repeated.as_bytes()).unwrap_err(), COMPLEX);
    }

    #[test]
    fn reject_invalid_or_oversized_models() {
        assert!(load("empty.stl", &[]).is_err());
        assert!(load("bad.OBJ", &[255]).is_err());
        assert!(load("bad.glb", b"glTF").is_err());
        assert!(load("bad.step", b"text").is_err());
        let too_large = JSON.replace("\"count\":3", "\"count\":1500001");
        assert_eq!(load("big.gltf", too_large.as_bytes()).unwrap_err(), COMPLEX);
        let external = JSON.replacen(
            "\"byteLength\":36",
            "\"byteLength\":36,\"uri\":\"missing.bin\"",
            1,
        );
        assert!(
            load("part.gltf", external.as_bytes())
                .unwrap_err()
                .contains("External")
        );
    }
}

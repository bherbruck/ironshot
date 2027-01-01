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

#[derive(Debug)]
struct Clip {
    name: String,
    valid: Result<(), &'static str>,
}

// Keep one active decoded clip. Additional clips are loaded on demand from
// the same local asset, without retaining a separate mesh per animation.
pub(super) struct Animation {
    bytes: Vec<u8>,
    clips: Vec<Clip>,
    scene: usize,
    variant: Option<usize>,
    pub index: usize,
    pub motion: import::Motion,
}

impl Animation {
    pub fn len(&self) -> usize {
        self.clips.len()
    }

    pub fn name(&self, index: usize) -> Option<&str> {
        self.clips.get(index).map(|c| c.name.as_str())
    }

    pub fn load(&self, index: usize) -> Result<(Scene, import::Motion), String> {
        self.clips
            .get(index)
            .ok_or("Unknown animation clip.")?
            .valid?;
        let options = import::GltfOptions {
            scene: Some(self.scene),
            clip: Some(index),
        };
        let model = match self.variant {
            Some(index) => options.from_slice_variant(&self.bytes, index),
            None => options.from_slice(&self.bytes),
        }
        .map_err(|e| e.to_string())?;
        Ok((model.scene, model.motion.ok_or("Missing animation clip.")?))
    }
}

#[derive(Default)]
pub(super) struct Rig {
    pub scenes: Vec<String>,
    pub scene: Option<usize>,
    pub cameras: Vec<import::GltfCamera>,
    pub camera: Option<usize>,
    pub has_lighting: bool,
    pub studio: bool,
}

pub(super) struct Model {
    pub scene: Scene,
    pub motion: Option<Animation>,
    pub rig: Rig,
}

#[derive(Clone, Copy, Default)]
pub(super) enum Playback {
    #[default]
    Preview,
    Film {
        clip: Option<usize>,
        variant: Option<usize>,
    },
}

#[cfg(test)]
fn load(name: &str, bytes: &[u8]) -> Result<Scene, String> {
    open(name, bytes, None, Playback::Preview).map(|model| model.scene)
}

pub(super) fn open(
    name: &str,
    bytes: &[u8],
    selected: Option<usize>,
    playback: Playback,
) -> Result<Model, String> {
    let mut motion = None;
    let mut rig = Rig::default();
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
            let variant = match playback {
                Playback::Preview => None,
                Playback::Film { variant, .. } => variant,
            };
            let (clips, scenes) = check_gltf(bytes, selected, variant)?;
            let selection = match playback {
                Playback::Preview => (!clips.is_empty()).then_some(0),
                Playback::Film { clip, .. } => clip,
            };
            if let Some(index) = selection {
                clips.get(index).ok_or("Unknown animation clip.")?.valid?;
            }
            let options = import::GltfOptions {
                scene: selected,
                clip: selection,
            };
            let model = match variant {
                Some(index) => options.from_slice_variant(bytes, index),
                None => options.from_slice(bytes),
            }
            .map_err(|e| e.to_string())?;
            if let Some(clip) = model.motion {
                motion = Some(Animation {
                    bytes: bytes.to_vec(),
                    clips,
                    scene: model.index,
                    variant,
                    index: selection.unwrap_or_default(),
                    motion: clip,
                });
            }
            rig = Rig {
                scenes,
                scene: Some(model.index),
                cameras: model.cameras,
                has_lighting: model.has_lighting,
                ..Default::default()
            };
            model.scene
        }
        "obj" | "stl" => {
            if let Playback::Film { clip, variant } = playback
                && (clip.is_some() || variant.is_some())
            {
                return Err("Only glTF files have clips and material variants.".into());
            }
            if selected.is_some() {
                return Err("Only glTF files have scene indices.".into());
            }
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
            let material = match playback {
                Playback::Preview => steel,
                Playback::Film { .. } => Material::default(),
            };
            scene.push(Instance::new(mesh, material));
            scene
        }
        _ => return Err("Choose a GLB, self-contained glTF, OBJ or STL file.".into()),
    };
    if !rig.has_lighting && matches!(playback, Playback::Film { .. }) {
        scene.lighting.studio = Some(Studio {
            intensity: 0.35,
            rotation: 0.,
        });
    } else if !rig.has_lighting {
        scene.lighting.background = Vec3::new(0.009, 0.015, 0.027);
        scene.lighting.ambient = Vec3::new(0.055, 0.064, 0.083);
        scene.lighting.studio = Some(Studio {
            intensity: 0.36,
            rotation: 0.0,
        });
    }
    scene.validate().map_err(|e| e.to_string())?;
    let (lo, hi) = scene.bounds().ok_or("The model has no visible geometry.")?;
    let diagonal = (hi - lo).length();
    if !diagonal.is_finite() || diagonal == 0.0 {
        return Err("The model must have finite, nonzero dimensions.".into());
    }
    Ok(Model { scene, motion, rig })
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
fn check_gltf(
    bytes: &[u8],
    scene: Option<usize>,
    variant: Option<usize>,
) -> Result<(Vec<Clip>, Vec<String>), String> {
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
    if doc.nodes.len() > MAX_PARTS * 4
        || doc.scenes.len() > MAX_PARTS
        || doc.animations.len() > MAX_PARTS
    {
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
    let validate = |clip: &gltf::json::Animation| {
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
        Ok(())
    };
    let scenes = doc
        .scenes
        .iter()
        .enumerate()
        .map(|(index, scene)| {
            scene
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Scene {}", index + 1))
        })
        .collect();
    let mut clips: Vec<_> = doc
        .animations
        .iter()
        .enumerate()
        .map(|(index, clip)| Clip {
            name: clip
                .name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Clip {}", index + 1)),
            valid: validate(clip),
        })
        .collect();
    if clips.is_empty() && import::has_material_animation(&doc, scene, variant) {
        clips.push(Clip {
            name: "Material animation".into(),
            valid: Ok(()),
        });
    }
    Ok((clips, scenes))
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

    fn animated_model() -> String {
        let bin: Vec<_> = [
            0f32, 0., 0., 1., 0., 0., 0., 1., 0., 0., 1., 0., 0., 0., 4., 0., 0.,
        ]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
        JSON.replace("\"byteLength\":36", "\"byteLength\":68")
            .replacen("\"byteLength\":68", &format!("\"byteLength\":68,\"uri\":\"data:application/octet-stream;base64,{}\"", STANDARD.encode(bin)), 1)
            .replace(r#"}],
        "materials""#, r#"},
        {"bufferView":0,"byteOffset":36,"componentType":5126,"type":"SCALAR","count":2,"min":[0],"max":[1]},
        {"bufferView":0,"byteOffset":44,"componentType":5126,"type":"VEC3","count":2}],
        "animations":[{"name":"Slide","channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}],"samplers":[{"input":1,"output":2}]},
        {"channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}],"samplers":[{"input":1,"output":2,"interpolation":"STEP"}]}],
        "materials""#)
    }
    #[test]
    fn step_key_at_frame_eleven_moves_mesh_and_camera_on_the_same_frame() {
        use serde_json::json;

        let mut doc: serde_json::Value = serde_json::from_str(JSON).unwrap();
        let triangle = [0., 0., 0., 1., 0., 0., 0., 1., 0.];
        let times = [0., 11. / 24., 6.];
        let translations = [0., 0., 0., 4., 0., 0., 8., 0., 0.];
        let bin: Vec<_> = triangle
            .into_iter()
            .chain(times)
            .chain(translations)
            .flat_map(f32::to_le_bytes)
            .collect();
        doc["buffers"][0] = json!({
            "byteLength":bin.len(), "uri":format!("data:application/octet-stream;base64,{}", STANDARD.encode(bin))
        });
        doc["bufferViews"].as_array_mut().unwrap().extend([
            json!({"buffer":0,"byteOffset":36,"byteLength":12}),
            json!({"buffer":0,"byteOffset":48,"byteLength":36}),
        ]);
        doc["accessors"].as_array_mut().unwrap().extend([
            json!({"bufferView":1,"componentType":5126,"type":"SCALAR","count":3,"min":[0],"max":[6]}),
            json!({"bufferView":2,"componentType":5126,"type":"VEC3","count":3}),
        ]);
        doc["nodes"][0]["camera"] = json!(0);
        doc["cameras"] = json!([{"type":"perspective","perspective":{"yfov":1,"znear":0.1}}]);
        doc["animations"] = json!([{
            "channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}],
            "samplers":[{"input":1,"output":2,"interpolation":"STEP"}]
        }]);
        let mut shot = super::super::Shot::open("step.gltf", doc.to_string().as_bytes()).unwrap();
        shot.select_camera(Some(0)).unwrap();
        let view = super::super::View {
            aspect: 1.,
            yaw: 0.,
            pitch: 0.,
            zoom: 1.,
            ortho: false,
        };
        for (frame, expected) in [(10., 0.), (11., 4.), (144., 8.), (10.99, 0.), (11., 4.)] {
            assert_eq!(shot.sample(frame / 144., view).eye.x, expected);
            assert_eq!(shot.scene.instances[0].transform.w_axis.x, expected);
        }
    }

    #[test]
    fn shader_only_clip_respects_part_and_scene_finishes_when_seeking() {
        let mut doc: serde_json::Value = serde_json::from_str(&animated_model()).unwrap();
        doc.as_object_mut().unwrap().remove("animations");
        doc["materials"][0]["extras"] = serde_json::json!({
            "ironshot_shader": {
                "version":1,"size":[4,4],"nodes":[],"outputs":{"base_color":[1,0,0]},
                "animation":{"clip":0,"duration":2,"tracks":[
                    {"path":"outputs.base_color","keys":[[0,[1,0,0]],[2,[0,0,1]]]}
                ]}
            }
        });
        let mut model =
            super::super::Shot::open_scene("paint.gltf", doc.to_string().as_bytes(), None).unwrap();
        let clip = model.animation().unwrap();
        assert_eq!(clip.name(0), Some("Material animation"));
        assert_eq!(clip.motion.duration(), 2.);
        let id = model.scene.instances[0].id;
        let view = super::super::View {
            aspect: 1.,
            yaw: 0.,
            pitch: 0.,
            zoom: 1.,
            ortho: false,
        };
        model.sample(1., view);
        assert_eq!(model.scene.instances[0].material.albedo, Vec3::Z);
        model.look("steel", "original", 0., 0., false, 1.).unwrap();
        model.sample(0.5, view);
        assert_eq!(model.scene.instances[0].material, Material::steel());
        model.part_finish(id, "original").unwrap();
        model.sample(0.5, view);
        assert_eq!(
            model.scene.instances[0].material.albedo,
            Vec3::new(0.5, 0., 0.5)
        );
        model.clear_part_finishes();
        model.sample(1., view);
        assert_eq!(model.scene.instances[0].material, Material::steel());
    }

    #[test]
    fn imported_camera_and_lights_follow_the_active_clip_and_reset_after_studio_changes() {
        let json = animated_model();
        let view = super::super::View {
            aspect: 1.,
            yaw: 0.,
            pitch: 0.,
            zoom: 1.,
            ortho: false,
        };
        let rigged = json.replace(
            r#""nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}]"#,
            r#""nodes":[{"mesh":0,"children":[1,2]},
                {"camera":0,"translation":[0,0,4]},
                {"extensions":{"KHR_lights_punctual":{"light":0}},"translation":[1,2,3]}],
            "extensionsUsed":["KHR_lights_punctual"],
            "extensions":{"KHR_lights_punctual":{"lights":[{"type":"point","intensity":12}]}},
            "cameras":[{"name":"Dolly","type":"perspective","perspective":{"yfov":1,"znear":0.1,"zfar":100}}],
            "scenes":[{"nodes":[0]},{"name":"Detail","nodes":[0]}]"#
        );
        let mut model =
            super::super::Shot::open_scene("rig.gltf", rigged.as_bytes(), Some(1)).unwrap();
        assert_eq!(model.rig.scene, Some(1));
        assert_eq!(model.rig.scenes, ["Scene 1", "Detail"]);
        assert_eq!(model.rig.cameras[0].name.as_deref(), Some("Dolly"));
        assert!(model.rig.has_lighting);
        model.select_camera(Some(0)).unwrap();
        assert!(model.select_camera(Some(1)).is_err());
        assert_eq!(model.sample(0.5, view).eye, Vec3::new(2., 0., 4.));
        assert_eq!(
            model.scene.lighting.punctual[0].position,
            Vec3::new(3., 2., 3.)
        );
        model.look("original", "warm", 0., 0., false, 1.).unwrap();
        assert_eq!(model.sample(1., view).eye.x, 4.);
        assert!(model.scene.lighting.punctual.is_empty());
        model
            .look("original", "original", 0., 0., false, 1.)
            .unwrap();
        model.sample(0., view);
        assert_eq!(
            model.scene.lighting.punctual[0].position,
            Vec3::new(1., 2., 3.)
        );
    }
    #[test]
    fn clips_seek_with_a_fixed_camera_and_switch_without_losing_materials() {
        let json = animated_model();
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
        let clips = shot.animation().unwrap();
        assert_eq!(clips.len(), 2);
        assert_eq!(clips.name(0), Some("Slide"));
        assert_eq!(clips.name(1), Some("Clip 2"));
        assert_eq!(clips.motion.duration(), 1.);
        let id = shot.scene.instances[0].id;
        shot.part_finish(id, "copper").unwrap();
        shot.select_clip(1).unwrap();
        assert_eq!(
            shot.scene.instances[0].material.albedo,
            Material::copper().albedo
        );
        shot.sample(0.5, view);
        assert_eq!(shot.scene.instances[0].transform.w_axis.x, 0.);
        shot.sample(1., view);
        assert_eq!(shot.scene.instances[0].transform.w_axis.x, 4.);
        assert!(shot.select_clip(2).is_err());
        assert_eq!(shot.animation().unwrap().index, 1);
        assert_eq!(shot.scene.instances[0].transform.w_axis.x, 4.);
        shot.select_clip(0).unwrap();
        shot.sample(0.5, view);
        assert_eq!(shot.scene.instances[0].transform.w_axis.x, 2.);
    }

    #[test]
    fn budget_counts_each_placement_of_a_shared_mesh() {
        let repeated = JSON
            .replace("\"count\":3", "\"count\":900000")
            .replace("[{\"mesh\":0}]", "[{\"mesh\":0},{\"mesh\":0}]");
        assert_eq!(
            check_gltf(repeated.as_bytes(), None, None).unwrap_err(),
            COMPLEX
        );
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

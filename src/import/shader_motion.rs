//! Bind animated glTF finishes once per material, then share the result
//! across all parts using that material at the same time.
use super::{
    ImportError, Instance, Material, Motion,
    materials::{self, Surface},
};
use crate::{shader::Graph, texture::TextureSet};
use glam::Vec4;
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    fmt,
    sync::{Arc, Mutex},
};

/// Detect a material-only animation (clip zero) in a scene and variant.
/// Used for enumerating clips without loading geometry or decoding maps.
/// This is a metadata hint. The importer still validates the full graph.
pub fn has_material_animation(
    root: &gltf::json::Root,
    scene: Option<usize>,
    variant: Option<usize>,
) -> bool {
    let index = scene.or_else(|| root.scene.map(|i| i.value())).unwrap_or(0);
    let Some(scene) = root.scenes.get(index) else {
        return false;
    };
    let mut nodes = scene.nodes.clone();
    let mut visited = HashSet::new();
    let mut meshes = HashSet::new();
    let mut materials = HashSet::new();
    while let Some(node) = nodes.pop() {
        if !visited.insert(node.value()) {
            continue;
        }
        let Some(node) = root.nodes.get(node.value()) else {
            continue;
        };
        if let Some(children) = &node.children {
            nodes.extend_from_slice(children);
        }
        let Some(mesh) = node.mesh.filter(|id| meshes.insert(id.value())) else {
            continue;
        };
        let Some(mesh) = root.meshes.get(mesh.value()) else {
            continue;
        };
        for primitive in &mesh.primitives {
            let alternate = variant.and_then(|v| {
                primitive
                    .extensions
                    .as_ref()?
                    .khr_materials_variants
                    .as_ref()?
                    .mappings
                    .iter()
                    .find(|m| m.variants.iter().any(|&id| id as usize == v))
                    .map(|m| m.material as usize)
            });
            if let Some(id) = alternate.or_else(|| primitive.material.map(|i| i.value())) {
                materials.insert(id);
            }
        }
    }
    materials.into_iter().any(|id| {
        root.materials
            .get(id)
            .and_then(|m| m.extras.as_ref())
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw.get()).ok())
            .is_some_and(|value| value["ironshot_shader"]["animation"]["clip"].as_u64() == Some(0))
    })
}

#[derive(Clone)]
struct Finish {
    time: f32,
    material: Material,
    rotation: Option<f32>,
    textures: Option<Arc<TextureSet>>,
}

// One shared program and a bounded last-pose cache per glTF material.
// Neither cloned motions nor repeated instances duplicate baked pixels.
pub(super) struct Program {
    index: usize,
    graph: Box<Graph>,
    uses_uv: bool,
    duration: f32,
    last: Mutex<Finish>,
}

impl fmt::Debug for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Program")
            .field("material", &self.index)
            .field("duration", &self.duration)
            .finish_non_exhaustive()
    }
}

impl Program {
    pub fn new(
        index: usize,
        graph: Box<Graph>,
        duration: f32,
        material: Material,
        textures: Option<Arc<TextureSet>>,
    ) -> Self {
        let rotation = graph.rotation();
        Self {
            index,
            uses_uv: graph.uses_uv(),
            graph,
            duration,
            last: Mutex::new(Finish {
                time: 0.,
                material,
                rotation,
                textures,
            }),
        }
    }

    fn sample(&self, seconds: f32) -> Result<Finish, ImportError> {
        let time = seconds.min(self.duration);
        // Baking may invoke Rayon. Do not hold a cache lock while yielding
        // the worker to another frame that could need this same material.
        {
            let last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            if last.time == time {
                return Ok(last.clone());
            }
        }
        let error = |e: crate::shader::ShaderError| ImportError::Shader {
            material: self.index,
            message: e.to_string(),
        };
        let graph = self.graph.at(time).map_err(error)?;
        let (material, maps) = graph.bake().map_err(error)?;
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if last.time != time {
            *last = Finish {
                time,
                material,
                rotation: graph.rotation(),
                textures: (!maps.is_empty()).then(|| Arc::new(maps)),
            };
        }
        Ok(last.clone())
    }
}

#[derive(Clone, Debug)]
struct Track {
    rotation: Option<f32>,
    shader: Option<Arc<Program>>,
    tint: Vec4,
    paint: Option<Arc<TextureSet>>,
}

#[derive(Default, Clone, Debug)]
pub(super) struct MaterialTracks {
    pub duration: f32,
    base: HashMap<u32, Track>,
    variants: HashMap<(usize, u32), Track>,
    pub variant_count: usize,
    variant: Option<usize>,
    paused: bool,
    disabled: HashSet<u32>,
    abbe: Option<f32>,
}

impl MaterialTracks {
    pub fn bind(&mut self, part: &Instance, variant: Option<usize>, surface: &Surface, tint: Vec4) {
        if let Some(program) = &surface.animated {
            self.duration = self.duration.max(program.duration);
        }
        let track = Track {
            rotation: surface.rotation,
            shader: surface.animated.clone(),
            tint,
            // Scalar animation can share static vertex paint even when
            // non-uniform vertex colors required a face atlas.
            paint: surface
                .animated
                .as_ref()
                .filter(|p| !p.uses_uv)
                .and_then(|_| part.textures.clone()),
        };
        if let Some(variant) = variant {
            // A static variant also masks a default animated material.
            self.variants.insert((variant, part.id), track);
        } else if track.rotation.is_some() || track.shader.is_some() {
            self.base.insert(part.id, track);
        }
    }

    pub fn pose(&self, time: f32) -> Pose<'_> {
        Pose {
            tracks: self,
            time,
            frames: HashMap::new(),
        }
    }
}

pub(super) struct Pose<'a> {
    tracks: &'a MaterialTracks,
    time: f32,
    frames: HashMap<usize, Finish>,
}

impl Pose<'_> {
    pub fn apply(&mut self, part: &mut Instance) -> Result<(), ImportError> {
        let tracks = self.tracks;
        if tracks.paused || tracks.disabled.contains(&part.id) {
            return Ok(());
        }
        let Some(track) = tracks
            .variant
            .and_then(|v| tracks.variants.get(&(v, part.id)))
            .or_else(|| tracks.base.get(&part.id))
        else {
            return Ok(());
        };
        let rotation = if let Some(program) = &track.shader {
            let finish = match self.frames.entry(program.index) {
                Entry::Occupied(s) => s.into_mut(),
                Entry::Vacant(s) => s.insert(program.sample(self.time)?),
            };
            part.material = finish.material;
            part.material.albedo *= track.tint.truncate();
            part.material.opacity *= track.tint.w;
            if let Some(abbe) = tracks.abbe
                && part.material.transmission > 0.
            {
                part.material.abbe = abbe;
            }
            part.textures = finish.textures.clone().or_else(|| track.paint.clone());
            finish.rotation
        } else {
            track.rotation
        };
        if let Some(angle) = rotation {
            materials::orient(part, angle);
        }
        Ok(())
    }
}

impl Motion {
    /// Pause imported material changes, including brush orientation, when
    /// applying an override to this instance ID. Geometry still animates.
    pub fn set_material_enabled(&mut self, id: u32, enabled: bool) {
        if enabled {
            self.materials.disabled.remove(&id);
        } else {
            self.materials.disabled.insert(id);
        }
    }

    /// Globally pause or resume imported materials without clearing per-part overrides.
    pub fn set_materials_enabled(&mut self, enabled: bool) {
        self.materials.paused = !enabled;
    }

    /// Override dispersion on transmissive animated finishes at the next seek.
    /// Pass None to restore the value from the graph.
    pub fn set_abbe_override(&mut self, abbe: Option<f32>) {
        self.materials.abbe = abbe;
    }

    /// Select matching animation tracks after applying a captured variant
    /// from [super::GltfOptions::load_variants] to a fresh scene copy.
    /// For single-variant imports the chosen finish is already the default.
    pub fn set_material_variant(&mut self, variant: Option<usize>) -> Result<(), ImportError> {
        let available = self.materials.variant_count;
        if let Some(requested) = variant
            && requested >= available
        {
            return Err(ImportError::Variant {
                requested,
                available,
            });
        }
        self.materials.variant = variant;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::has_material_animation;

    #[test]
    fn enumerate_only_visible_shader_clips_before_import() {
        // Metadata inspection runs before glTF validation. Even a malformed
        // node cycle must terminate and should not hide a reachable mesh.
        let root = gltf::json::Root::from_slice(
            br#"{
            "asset":{"version":"2.0"},
            "scene":1,
            "scenes":[{"nodes":[0]},{"nodes":[1]}],
            "nodes":[{"mesh":0},{"children":[1,2]},{"mesh":1}],
            "meshes":[
                {"primitives":[{"attributes":{},"material":0}]},
                {"primitives":[{"attributes":{},"material":1,"extensions":{
                    "KHR_materials_variants":{"mappings":[{"material":0,"variants":[0]}]}
                }}]}
            ],
            "materials":[{"extras":{"ironshot_shader":{"animation":{"clip":0}}}},{}]
        }"#,
        )
        .unwrap();
        assert!(!has_material_animation(&root, None, None));
        assert!(has_material_animation(&root, Some(0), None));
        assert!(has_material_animation(&root, None, Some(0)));
        assert!(!has_material_animation(&root, Some(9), None));
    }
}

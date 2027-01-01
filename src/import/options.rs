use super::{
    GltfCamera,
    ImportError::{self, Invalid},
    Motion, Scene,
    budget::Budget,
    buffers, directory, parse, read_gltf, scene,
};
use std::path::Path;

/// Select a scene and, optionally, an animation clip. Both use zero-based
/// indices in the source document, even when the default scene is not first.
///
/// ```no_run
/// use ironshot::import::GltfOptions;
/// let mut model = GltfOptions { scene: Some(1), clip: Some(0) }.load("assembly.glb")?;
/// model.try_pose(0.75)?;
/// if let Some(view) = model.cameras.first() {
///     assert!(view.camera.is_valid());
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GltfOptions {
    /// Default scene, or the first scene, when absent.
    pub scene: Option<usize>,
    /// Load only the rest pose when absent.
    pub clip: Option<usize>,
}

/// One glTF scene. Cameras follow breadth-first node order. A camera definition
/// instanced twice appears twice, each with its own world transform.
#[derive(Clone, Debug)]
pub struct GltfScene {
    pub index: usize,
    pub name: Option<String>,
    pub scene: Scene,
    /// The selected scene authored lights or supplied Ironshot lighting extras.
    pub has_lighting: bool,
    pub cameras: Vec<GltfCamera>,
    pub motion: Option<Motion>,
}

impl GltfScene {
    /// Seek the imported geometry, cameras and lights together. With no clip
    /// selected the scene stays in its rest pose. Keep camera and light order
    /// fixed when seeking. Part bindings use stable instance IDs.
    pub fn try_pose(&mut self, seconds: f32) -> Result<(), ImportError> {
        if let Some(motion) = &self.motion {
            motion.pose_with_cameras(&mut self.scene, &mut self.cameras, seconds)?;
        }
        Ok(())
    }
}

impl GltfOptions {
    /// Read a .gltf or .glb file. External buffers and images are restricted
    /// to the directory containing the model.
    pub fn load(self, path: impl AsRef<Path>) -> Result<GltfScene, ImportError> {
        let path = path.as_ref();
        if !path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("glb") || ext.eq_ignore_ascii_case("gltf"))
        {
            return Err(Invalid("expected a .glb or .gltf file"));
        }
        let root = directory(path);
        self.decode(&read_gltf(path)?, Some(root), |uri, len| {
            buffers::read(root, uri, len)
        })
    }

    /// Read a self-contained glTF or GLB in memory. No file or network access.
    pub fn from_slice(self, bytes: &[u8]) -> Result<GltfScene, ImportError> {
        self.from_slice_with_buffers(bytes, |_, _| {
            Err(Invalid("in-memory glTF must contain all buffers"))
        })
    }

    /// As in [super::gltf_scene_with_buffers], images must be embedded.
    pub fn from_slice_with_buffers(
        self,
        bytes: &[u8],
        external: impl FnMut(&str, usize) -> Result<Vec<u8>, ImportError>,
    ) -> Result<GltfScene, ImportError> {
        self.decode(bytes, None, external)
    }

    fn decode(
        self,
        bytes: &[u8],
        root: Option<&Path>,
        external: impl FnMut(&str, usize) -> Result<Vec<u8>, ImportError>,
    ) -> Result<GltfScene, ImportError> {
        let super::Parsed {
            document,
            blob,
            surfaces,
        } = parse(bytes)?;
        let index = self
            .scene
            .or_else(|| document.default_scene().map(|s| s.index()))
            .unwrap_or(0);
        let selected = document.scenes().nth(index).ok_or(ImportError::Scene {
            requested: index,
            available: document.scenes().len(),
        })?;
        let clip = self
            .clip
            .map(|requested| {
                document
                    .animations()
                    .nth(requested)
                    .ok_or(ImportError::Clip {
                        requested,
                        available: document.animations().len(),
                    })
            })
            .transpose()?;
        let buffers = buffers::resolve(&document, blob, external)?;
        let mut budget = Budget::default();
        let motion = clip
            .map(|clip| Motion::decode(&document, clip, &buffers, &mut budget))
            .transpose()?;
        scene::assemble(
            &document,
            selected,
            &surfaces,
            &buffers,
            root,
            motion,
            &mut budget,
        )
    }
}

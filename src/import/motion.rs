use super::{
    GltfCamera, GltfOptions,
    ImportError::{self, Invalid},
    Scene,
    budget::Budget,
    deform::Deformation,
    rig::Rig,
    scene,
    shader_motion::MaterialTracks,
};
use glam::{Mat4, Quat, Vec3, Vec4};
use gltf::{
    accessor::{DataType, Dimensions},
    animation::{Channel, Interpolation, Property, util::ReadOutputs},
    scene::Transform,
};
use std::{collections::HashMap, path::Path, sync::Arc};

/// Load a zero-based animation clip and the default (or first) scene of
/// a .gltf or .glb. The returned scene starts at its authored rest pose.
/// [Motion::pose] updates it in place without reloading any geometry.
///
/// ```no_run
/// use ironshot::import::load_animated;
/// let (mut scene, clip) = load_animated("assembly.glb", 0)?;
/// clip.pose(&mut scene, clip.duration() * 0.5);
/// scene.validate()?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn load_animated(
    path: impl AsRef<Path>,
    clip_index: usize,
) -> Result<(Scene, Motion), ImportError> {
    let model = GltfOptions {
        scene: None,
        clip: Some(clip_index),
    }
    .load(path)?;
    Ok((model.scene, model.motion.expect("clip selected")))
}

/// Read an animation clip from a self-contained GLB or glTF in memory.
pub fn gltf_animated(bytes: &[u8], clip_index: usize) -> Result<(Scene, Motion), ImportError> {
    let model = GltfOptions {
        scene: None,
        clip: Some(clip_index),
    }
    .from_slice(bytes)?;
    Ok((model.scene, model.motion.expect("clip selected")))
}

/// Material graphs, node transforms, joint skinning and morph weights. Supports STEP,
/// LINEAR (shortest-arc SLERP for rotation) and CUBICSPLINE interpolation.
/// Each [Motion] belongs to the returned scene and its clones. Stable IDs
/// let callers reorder instances and add other parts without changing the clip.
#[derive(Clone, Debug)]
pub struct Motion {
    pub(super) index: usize,
    duration: f32,
    pub(super) rig: Rig,
    tracks: Vec<Tracks>,
    order: Vec<Node>,
    bindings: HashMap<u32, usize>,
    pub(super) materials: MaterialTracks,
    deformations: HashMap<u32, Arc<Deformation>>,
}

#[derive(Clone, Debug)]
struct Node {
    index: usize,
    parent: Option<usize>,
    local: Transform,
}

#[derive(Default, Debug, Clone)]
struct Tracks {
    translation: Option<Arc<Curve>>,
    rotation: Option<Arc<Curve>>,
    scale: Option<Arc<Curve>>,
    weights: Option<Arc<Curve>>,
}

impl Motion {
    pub(super) fn decode(
        document: &gltf::Document,
        clip: Option<gltf::Animation<'_>>,
        buffers: &[Vec<u8>],
        budget: &mut Budget,
    ) -> Result<Self, ImportError> {
        budget.bytes(document.nodes().len(), size_of::<Tracks>())?;
        let mut motion = Self {
            index: clip.as_ref().map_or(0, gltf::Animation::index),
            duration: 0.,
            rig: Rig::default(),
            tracks: vec![Tracks::default(); document.nodes().len()],
            order: Vec::new(),
            bindings: HashMap::new(),
            materials: MaterialTracks::default(),
            deformations: HashMap::new(),
        };
        let Some(clip) = clip else { return Ok(motion) };
        let tracks = &mut motion.tracks;
        let raw = &document.as_json().animations[clip.index()];
        budget.bytes(raw.samplers.len(), size_of::<Option<Arc<Curve>>>())?;
        let mut curves: Vec<Option<Arc<Curve>>> = vec![None; raw.samplers.len()];
        if raw.channels.is_empty() {
            return Err(Invalid("glTF animation has no channels"));
        }
        for channel in clip.channels() {
            // gltf 1.4 validates sampler indices but unwraps target indices
            // and property names. Check those fields before the typed reader.
            let target = &raw.channels[channel.index()].target;
            let gltf::json::validation::Checked::Valid(property) = target.path else {
                return Err(Invalid("invalid glTF animation property"));
            };
            let node = target.node.value();
            let Some(source) = document.as_json().nodes.get(node) else {
                return Err(Invalid("glTF animation node is out of range"));
            };
            if source.matrix.is_some() && property != Property::MorphTargetWeights {
                return Err(Invalid("animated glTF nodes must use TRS transforms"));
            }
            let slot = match property {
                Property::Translation => &mut tracks[node].translation,
                Property::Rotation => &mut tracks[node].rotation,
                Property::Scale => &mut tracks[node].scale,
                Property::MorphTargetWeights => &mut tracks[node].weights,
            };
            if slot.is_some() {
                return Err(Invalid("duplicate glTF animation target"));
            }
            let rotation = property == Property::Rotation;
            let targets = if property == Property::MorphTargetWeights {
                let count = source
                    .mesh
                    .and_then(|id| document.as_json().meshes.get(id.value()))
                    .and_then(|m| m.primitives.first())
                    .and_then(|p| p.targets.as_ref())
                    .map_or(0, Vec::len);
                if !(1..=1024).contains(&count) {
                    return Err(Invalid("invalid glTF morph animation target count"));
                }
                Some(count)
            } else {
                None
            };
            let entry = &mut curves[channel.sampler().index()];
            let curve = match entry {
                Some(curve) if curve.rotation != rotation || curve.targets != targets => {
                    return Err(Invalid("incompatible glTF sampler targets"));
                }
                Some(curve) => curve,
                None => entry.insert(Arc::new(Curve::read(
                    channel, buffers, rotation, targets, budget,
                )?)),
            };
            motion.duration = motion.duration.max(curve.times[curve.times.len() - 1]);
            *slot = Some(Arc::clone(curve));
        }
        Ok(motion)
    }

    pub(super) fn bind_node(&mut self, index: usize, parent: Option<usize>, local: Transform) {
        self.order.push(Node {
            index,
            parent,
            local,
        });
    }

    pub(super) fn bind_instance(&mut self, id: u32, node: usize) {
        self.bindings.insert(id, node);
    }

    pub(super) fn bind_deformation(&mut self, id: u32, deformation: Deformation) {
        if deformation.skinned() || self.tracks[self.bindings[&id]].weights.is_some() {
            self.deformations.insert(id, Arc::new(deformation));
        }
    }

    /// Duration in seconds, including any bound shader tracks.
    pub fn duration(&self) -> f32 {
        self.duration.max(self.materials.duration)
    }

    /// Stop animating imported lights before replacing or reordering them.
    /// Their current pose remains intact and geometry still follows the clip.
    pub fn unbind_lights(&mut self) {
        self.rig.unbind_lights();
    }

    /// Suspend camera-independent light animation when a viewer installs a
    /// different lighting preset. Restore the original light vectors before
    /// enabling these bindings again and seeking to the current time.
    pub fn set_lights_enabled(&mut self, enabled: bool) {
        self.rig.lights_paused = !enabled;
    }

    /// Estimate framing bounds from the current scene and 33 equally spaced poses.
    /// This leaves the scene unchanged. A fast excursion between samples can
    /// still fall outside the result.
    pub fn sampled_bounds(&self, scene: &Scene) -> Option<(Vec3, Vec3)> {
        let (mut lo, mut hi) = scene.bounds()?;
        let mut sample = scene.clone();
        let steps = if self.duration == 0. { 0 } else { 32 };
        for i in 0..=steps {
            let _ = self.try_pose_geometry(&mut sample, self.duration * (i as f32 / 32.));
            if let Some((a, b)) = sample.bounds() {
                lo = lo.min(a);
                hi = hi.max(b);
            }
        }
        Some((lo, hi))
    }

    /// Seek in seconds, holding each channel outside its authored range.
    /// Use `seconds.rem_euclid(motion.duration())` for positive-duration loops.
    /// Every sample starts from the authored local transforms. Like other
    /// animation, a zero scale requires handling before rendering a scene.
    /// Invalid deformations mark the part's transform singular for scene
    /// validation. Use [Motion::try_pose] for the underlying error.
    pub fn pose(&self, scene: &mut Scene, seconds: f32) {
        let _ = self.try_pose(scene, seconds);
    }

    /// Like [Motion::pose], with explicit error reporting for a degenerate
    /// animated mesh. A subsequent valid pose reconstructs its bind geometry.
    pub fn try_pose(&self, scene: &mut Scene, seconds: f32) -> Result<(), ImportError> {
        self.apply(scene, None, seconds, true)
    }

    /// Pose geometry and lights only. This skips material bakes and brush
    /// orientation, for example when preparing depth or motion vectors.
    pub fn try_pose_geometry(&self, scene: &mut Scene, seconds: f32) -> Result<(), ImportError> {
        self.apply(scene, None, seconds, false)
    }

    /// Return the camera at a given time without evaluating geometry. The
    /// camera index is its position in [super::GltfScene::cameras].
    pub fn camera_at(&self, index: usize, seconds: f32) -> Result<crate::Camera, ImportError> {
        self.rig
            .camera_at(index, &self.worlds(seconds.max(0.).min(self.duration)))
    }

    fn worlds(&self, time: f32) -> Vec<Mat4> {
        let mut world = vec![Mat4::IDENTITY; self.tracks.len()];
        for node in &self.order {
            let local = self.tracks[node.index].sample(&node.local, time);
            world[node.index] = node.parent.map_or(local, |parent| world[parent] * local);
        }
        world
    }

    pub(super) fn pose_with_cameras(
        &self,
        scene: &mut Scene,
        cameras: &mut [GltfCamera],
        seconds: f32,
    ) -> Result<(), ImportError> {
        self.apply(scene, Some(cameras), seconds, true)
    }

    fn apply(
        &self,
        scene: &mut Scene,
        cameras: Option<&mut [GltfCamera]>,
        seconds: f32,
        materials: bool,
    ) -> Result<(), ImportError> {
        let time = seconds.max(0.).min(self.duration);
        let world = self.worlds(time);
        self.rig.pose(&mut scene.lighting, cameras, &world)?;
        let mut pose = materials.then(|| self.materials.pose(seconds.max(0.)));
        for part in &mut scene.instances {
            if let Some(&index) = self.bindings.get(&part.id) {
                part.transform = world[index];
                if let Some(deformation) = self.deformations.get(&part.id) {
                    let weights = self.tracks[index].weights.as_ref().map(|curve| {
                        (0..curve.targets.unwrap_or_default())
                            .map(|i| curve.component(time, i).x)
                            .collect::<Vec<_>>()
                    });
                    if let Err(error) = deformation.apply(part, &world, weights.as_deref()) {
                        part.transform = Mat4::ZERO;
                        return Err(error);
                    }
                }
                if let Some(pose) = pose.as_mut() {
                    pose.apply(part)?;
                }
            }
        }
        Ok(())
    }
}

impl Tracks {
    fn sample(&self, local: &Transform, time: f32) -> Mat4 {
        match local {
            Transform::Matrix { matrix } => Mat4::from_cols_array_2d(matrix),
            Transform::Decomposed {
                translation,
                rotation,
                scale,
            } => {
                let t = self
                    .translation
                    .as_ref()
                    .map_or_else(|| Vec3::from_array(*translation), |c| c.at(time).truncate());
                let s = self
                    .scale
                    .as_ref()
                    .map_or_else(|| Vec3::from_array(*scale), |c| c.at(time).truncate());
                let r = self.rotation.as_ref().map_or_else(
                    || Quat::from_array(*rotation).normalize(),
                    |c| Quat::from_vec4(c.at(time)),
                );
                Mat4::from_scale_rotation_translation(s, r, t)
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Curve {
    times: Vec<f32>,
    values: Vec<Vec4>,
    interpolation: Interpolation,
    rotation: bool,
    targets: Option<usize>,
}

impl Curve {
    fn read(
        channel: Channel<'_>,
        buffers: &[Vec<u8>],
        rotation: bool,
        targets: Option<usize>,
        budget: &mut Budget,
    ) -> Result<Self, ImportError> {
        let sampler = channel.sampler();
        let input = sampler.input();
        let output = sampler.output();
        let interpolation = sampler.interpolation();
        let cubic = interpolation == Interpolation::CubicSpline;
        scene::check_layout(&input, Dimensions::Scalar)?;
        scene::check_layout(
            &output,
            if targets.is_some() {
                Dimensions::Scalar
            } else if rotation {
                Dimensions::Vec4
            } else {
                Dimensions::Vec3
            },
        )?;
        let float = output.data_type() == DataType::F32 && !output.normalized();
        let packed = (rotation || targets.is_some())
            && output.normalized()
            && matches!(
                output.data_type(),
                DataType::I8 | DataType::I16 | DataType::U8 | DataType::U16
            );
        if input.data_type() != DataType::F32 || input.normalized() || !(float || packed) {
            return Err(Invalid("invalid glTF animation component type"));
        }
        let stride = if cubic { 3 } else { 1 };
        if (cubic && input.count() < 2)
            || (input.count() * stride).checked_mul(targets.unwrap_or(1)) != Some(output.count())
        {
            return Err(Invalid("inconsistent glTF animation key counts"));
        }
        budget.bytes(input.count(), size_of::<f32>())?;
        budget.bytes(output.count(), size_of::<Vec4>())?;
        let reader = channel.reader(|b| Some(buffers[b.index()].as_slice()));
        let times: Vec<_> = reader
            .read_inputs()
            .ok_or(Invalid("missing glTF animation times"))?
            .collect();
        if times.iter().any(|t| !t.is_finite() || *t < 0.) || times.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(Invalid(
                "expected nonnegative, strictly increasing glTF animation times",
            ));
        }
        let mut values: Vec<_> = match reader.read_outputs() {
            Some(ReadOutputs::Scales(v) | ReadOutputs::Translations(v)) => {
                v.map(|p| Vec3::from_array(p).extend(0.)).collect()
            }
            Some(ReadOutputs::Rotations(q)) => q.into_f32().map(Vec4::from_array).collect(),
            Some(ReadOutputs::MorphTargetWeights(w)) => w.into_f32().map(Vec4::splat).collect(),
            _ => return Err(Invalid("missing glTF animation data")),
        };
        if values.iter().any(|v| !v.is_finite()) {
            return Err(Invalid("non-finite glTF animation value"));
        }
        if rotation {
            // CUBICSPLINE tangent vectors are derivatives, not unit quaternions.
            for value in values.iter_mut().skip(usize::from(cubic)).step_by(stride) {
                if (value.length_squared() - 1.).abs() > 0.02 {
                    return Err(Invalid("invalid glTF rotation key"));
                }
                *value = value.normalize();
            }
        }
        Ok(Self {
            times,
            values,
            interpolation,
            rotation,
            targets,
        })
    }

    fn at(&self, time: f32) -> Vec4 {
        self.component(time, 0)
    }

    fn component(&self, time: f32, component: usize) -> Vec4 {
        let cubic = self.interpolation == Interpolation::CubicSpline;
        let width = self.targets.unwrap_or(1);
        let key = |i: usize| (if cubic { 3 * i + 1 } else { i }) * width + component;
        let next = self.times.partition_point(|&t| t <= time);
        let i = next.saturating_sub(1);
        let a = self.values[key(i)];
        if next == 0 || next == self.times.len() || self.interpolation == Interpolation::Step {
            return a;
        }
        let b = self.values[key(next)];
        let dt = self.times[next] - self.times[i];
        let u = (time - self.times[i]) / dt;
        if cubic {
            // glTF tangents are per second. Scale by the segment duration
            // when evaluating the Hermite basis in normalized time.
            let out = self.values[key(i) + width];
            let incoming = self.values[key(next) - width];
            let v = 1. - u;
            let value = a * (v * v * (1. + 2. * u))
                + b * (u * u * (1. + 2. * v))
                + (out * v - incoming * u) * (dt * u * v);
            if self.rotation {
                value.try_normalize().unwrap_or(a)
            } else {
                value
            }
        } else if self.rotation {
            Vec4::from(Quat::from_vec4(a).slerp(Quat::from_vec4(b), u).normalize())
        } else {
            a.lerp(b, u)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::f32::consts::FRAC_1_SQRT_2;
    use std::fs;

    fn fixture(times: [f32; 2]) -> String {
        let mut values = vec![0., 0., 0., 1., 0., 0., 0., 1., 0.];
        values.extend(times);
        values.extend([0., 0., 0., 4., 0., 0.]);
        values.extend([0., 0., 0., 1., 0., 0., -FRAC_1_SQRT_2, -FRAC_1_SQRT_2]);
        values.extend([1., 1., 1., 2., 2., 2.]);
        values.extend([
            0., 0., 0., 0., 0., 0., 0., 4., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0.,
        ]);
        let bin = values
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        assert_eq!(bin.len(), 196);
        r#"{
            "asset":{"version":"2.0"},
            "buffers":[{"byteLength":196,"uri":"data:application/octet-stream;base64,DATA"}],
            "bufferViews":[{"buffer":0,"byteLength":196}],
            "accessors":[
                {"bufferView":0,"componentType":5126,"type":"VEC3","count":3,"min":[0,0,0],"max":[1,1,0]},
                {"bufferView":0,"byteOffset":36,"componentType":5126,"type":"SCALAR","count":2,"min":[0],"max":[2]},
                {"bufferView":0,"byteOffset":44,"componentType":5126,"type":"VEC3","count":2},
                {"bufferView":0,"byteOffset":68,"componentType":5126,"type":"VEC4","count":2},
                {"bufferView":0,"byteOffset":100,"componentType":5126,"type":"VEC3","count":2},
                {"bufferView":0,"byteOffset":124,"componentType":5126,"type":"VEC3","count":6}
            ],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}},{"attributes":{"POSITION":0}}]}],
            "nodes":[{"children":[1]},{"mesh":0,"translation":[1,0,0]},{"mesh":0,"translation":[8,0,0]}],
            "scenes":[{"nodes":[0,2]}],
            "animations":[
                {"samplers":[{"input":1,"output":2},{"input":1,"output":3},{"input":1,"output":4,"interpolation":"STEP"}],
                 "channels":[{"sampler":0,"target":{"node":0,"path":"translation"}},
                             {"sampler":1,"target":{"node":1,"path":"rotation"}},
                             {"sampler":2,"target":{"node":1,"path":"scale"}}]},
                {"samplers":[{"input":1,"output":5,"interpolation":"CUBICSPLINE"}],
                 "channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}]}
            ]
        }"#.replace("DATA",&STANDARD.encode(bin))
    }

    #[test]
    fn gltf_clip_moves_all_primitives_on_a_child_and_preserves_instancing() {
        let source = fixture([0., 2.]);
        let (mut scene, motion) = gltf_animated(source.as_bytes(), 0).unwrap();
        assert_eq!(motion.duration(), 2.);
        assert_eq!(scene.instances.len(), 4);
        scene.instances.reverse();
        motion.pose(&mut scene, 3.);
        let end = scene.instances[0].transform;
        assert!(
            end.transform_point3(Vec3::X)
                .abs_diff_eq(Vec3::new(5., 2., 0.), 1e-5)
        );
        motion.pose(&mut scene, 1.);
        let mid = scene.instances[0].transform;
        assert_eq!(mid, scene.instances[1].transform);
        let expected = Vec3::X * 3. + (Vec3::X + Vec3::Y).normalize();
        assert!(mid.transform_point3(Vec3::X).abs_diff_eq(expected, 1e-5));
        assert_eq!(
            scene.instances[2].transform.transform_point3(Vec3::ZERO),
            Vec3::X * 8.
        );
        assert!(Arc::ptr_eq(
            &scene.instances[2].mesh,
            &scene.instances[0].mesh
        ));
        motion.pose(&mut scene, 2.);
        assert_eq!(scene.instances[0].transform, end);
    }

    #[test]
    fn cubic_tangents_scale_with_seconds_and_rotations_stay_normalized() {
        let source = fixture([0., 2.]);
        let (mut scene, motion) = gltf_animated(source.as_bytes(), 1).unwrap();
        motion.pose(&mut scene, 1.);
        assert_eq!(
            scene.instances[2].transform.transform_point3(Vec3::ZERO),
            Vec3::new(1., 1., 0.)
        );
        let q = Curve {
            times: vec![0., 2.],
            values: vec![
                Vec4::ZERO,
                Vec4::W,
                Vec4::ZERO,
                Vec4::ZERO,
                Vec4::Y,
                Vec4::ZERO,
            ],
            rotation: true,
            targets: None,
            interpolation: Interpolation::CubicSpline,
        };
        assert!(q.at(1.).abs_diff_eq((Vec4::W + Vec4::Y).normalize(), 1e-6));
    }

    #[test]
    fn animated_file_uses_the_same_external_buffer_policy_as_static_import() {
        let root = std::env::temp_dir().join(format!("ironshot-motion-{}", std::process::id()));
        let model = root.join("assembly.gltf");
        let data = root.join("tracks.bin");
        let source = fixture([0., 2.]);
        let uri = source
            .split(r#""uri":""#)
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let bin = STANDARD.decode(uri.split_once(',').unwrap().1).unwrap();
        let external = source.replace(uri, "tracks.bin");
        assert!(gltf_animated(external.as_bytes(), 0).is_err());
        fs::create_dir(&root).unwrap();
        fs::write(&model, external).unwrap();
        fs::write(&data, bin).unwrap();
        let result = load_animated(&model, 1);
        fs::remove_file(model).unwrap();
        fs::remove_file(data).unwrap();
        fs::remove_dir(root).unwrap();
        let (scene, clip) = result.unwrap();
        assert_eq!(scene.instances.len(), 4);
        assert_eq!(clip.duration(), 2.);
    }

    #[test]
    fn bad_animation_assets_return_errors() {
        let source = fixture([0., 2.]);
        assert!(matches!(
            gltf_animated(source.as_bytes(), 2),
            Err(ImportError::Clip { available: 2, .. })
        ));
        for invalid in [
            fixture([1., 1.]),
            fixture([-1., 2.]),
            fixture([0., f32::NAN]),
            source.replace(r#""node":0"#, r#""node":81"#),
            source.replace(r#""output":3"#, r#""output":2"#),
            source.replace(r#""output":2"#, r#""output":5"#),
            source.replace(r#""byteOffset":44"#, r#""byteOffset":180"#),
            source.replace(r#""path":"scale""#, r#""path":"rotation""#),
            source.replace(r#""path":"scale""#, r#""path":"unknown""#),
        ] {
            assert!(gltf_animated(invalid.as_bytes(), 0).is_err());
        }
    }
}

//! Bake transform animation while sharing all static vertex and material data.
use super::{Buffers, ExportError, Scene, Value, encode_scene, json, requires_baking, rig};
use crate::import::GltfCamera;
use glam::Quat;
use std::sync::Arc;

#[derive(Default, Clone, Debug)]
struct Keys {
    translations: Vec<[f32; 3]>,
    rotations: Vec<[f32; 4]>,
    scales: Vec<[f32; 3]>,
}

/// A dense, fixed-frame-rate sequence of rigid instance poses.
/// Keep the same visible meshes, IDs, order and finishes between pushes.
/// Include the last boundary pose so a loop with N frames has N+1 keys.
#[derive(Clone, Debug)]
pub struct TransformClip {
    base: Scene,
    cameras: Option<Vec<GltfCamera>>,
    tracks: Vec<Keys>,
    fps: u32,
}

impl TransformClip {
    /// Capture the first pose.
    pub fn new(scene: &Scene, fps: u32) -> Result<Self, ExportError> {
        Self::start(scene, None, fps)
    }

    /// Capture visible parts, cameras and directional, point and spot lights.
    /// Use [Self::push_with_cameras] for each subsequent pose.
    pub fn new_with_cameras(
        scene: &Scene,
        cameras: &[GltfCamera],
        fps: u32,
    ) -> Result<Self, ExportError> {
        Self::start(scene, Some(cameras), fps)
    }

    fn start(scene: &Scene, cameras: Option<&[GltfCamera]>, fps: u32) -> Result<Self, ExportError> {
        if !(1..=240).contains(&fps) {
            return Err(ExportError::Animation);
        }
        let n = scene.instances.iter().filter(|p| p.visible).count();
        let n = n + cameras.map_or(0, |views| {
            views.len() + scene.lighting.lights.len() + scene.lighting.punctual.len()
        });
        if n == 0 {
            return Err(ExportError::Empty);
        }
        let mut result = Self {
            base: scene.clone(),
            cameras: cameras.map(<[_]>::to_vec),
            tracks: vec![Keys::default(); n],
            fps,
        };
        result.append(scene, cameras)?;
        Ok(result)
    }
    pub fn fps(&self) -> u32 {
        self.fps
    }
    pub fn frames(&self) -> usize {
        self.tracks[0].translations.len() - 1
    }
    pub fn scene(&self) -> &Scene {
        &self.base
    }
    /// Lenses at the first key, in the order used for each pose.
    pub fn cameras(&self) -> &[GltfCamera] {
        self.cameras.as_deref().unwrap_or_default()
    }

    /// Append one pose. Deformed meshes and shear require a different representation.
    pub fn push(&mut self, scene: &Scene) -> Result<(), ExportError> {
        self.append(scene, None)
    }

    /// Append one complete pose in the original order. Lens and photometric
    /// settings must stay constant. Camera and light transforms can animate.
    pub fn push_with_cameras(
        &mut self,
        scene: &Scene,
        cameras: &[GltfCamera],
    ) -> Result<(), ExportError> {
        self.append(scene, Some(cameras))
    }

    fn append(&mut self, scene: &Scene, cameras: Option<&[GltfCamera]>) -> Result<(), ExportError> {
        scene.validate()?;
        let original = self.base.instances.iter().filter(|p| p.visible);
        let now = scene.instances.iter().filter(|p| p.visible);
        if now.clone().count() != original.clone().count()
            || self.tracks[0].translations.len() >= 1_000_001
        {
            return Err(ExportError::Animation);
        }
        let mut transforms = Vec::with_capacity(self.tracks.len());
        for (a, b) in original.zip(now) {
            let m = b.transform;
            if a.id != b.id
                || !Arc::ptr_eq(&a.mesh, &b.mesh)
                || a.material != b.material
                || !match (&a.textures, &b.textures) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
                || requires_baking(m)
            {
                return Err(ExportError::Animation);
            }
            let (scale, rot, t) = m.to_scale_rotation_translation();
            if !rot.is_finite() || !scale.is_finite() || scale.abs().min_element() == 0. {
                return Err(ExportError::Animation);
            }
            transforms.push((scale, rot.normalize(), t));
        }
        match (&self.cameras, cameras) {
            (None, None) => {}
            (Some(base), Some(views))
                if rig::compatible(&self.base.lighting, &scene.lighting, base, views) =>
            {
                transforms.extend(rig::poses(&scene.lighting, views)?);
            }
            _ => return Err(ExportError::Animation),
        }
        for (keys, (scale, mut rot, t)) in self.tracks.iter_mut().zip(transforms) {
            if let Some(q) = keys.rotations.last()
                && rot.dot(Quat::from_array(*q)) < 0.
            {
                rot = -rot
            }
            keys.translations.push(t.to_array());
            keys.rotations.push(rot.to_array());
            keys.scales.push(scale.to_array());
        }
        Ok(())
    }

    pub fn glb(&self) -> Result<Vec<u8>, ExportError> {
        self.glb_with_variants(&[])
    }

    /// Encode one animation shared by the default surface and all finishes.
    /// Overrides refer to part IDs in the first frame.
    pub fn glb_with_variants(
        &self,
        variants: &[super::MaterialVariant],
    ) -> Result<Vec<u8>, ExportError> {
        encode_scene(&self.base, self.cameras.as_deref(), Some(self), variants)
    }

    pub(super) fn write(&self, doc: &mut Value, data: &mut Buffers) -> Result<(), ExportError> {
        let count = self.frames() + 1;
        if count < 2 {
            return Err(ExportError::Animation);
        }
        let time = |i: usize| i as f32 / self.fps as f32;
        let input = data.track((0..count).map(|i| [time(i)]))?;
        data.accessors[input]["min"] = json!([0]);
        data.accessors[input]["max"] = json!([time(count - 1)]);
        let mut channels = Vec::new();
        let mut samplers = Vec::new();
        for (idx, k) in self.tracks.iter().enumerate() {
            let node = &mut doc["nodes"][idx];
            node.as_object_mut().unwrap().remove("matrix");
            let mut channel = |path: &str, output: usize| {
                channels.push(json!({"target":{"node":idx,"path":path},"sampler":samplers.len()}));
                samplers.push(json!({"input":input,"output":output,"interpolation":"LINEAR"}));
            };
            node["translation"] = json!(k.translations[0]);
            node["rotation"] = json!(k.rotations[0]);
            node["scale"] = json!(k.scales[0]);
            if k.translations.iter().any(|v| v != &k.translations[0]) {
                channel("translation", data.track(k.translations.iter().copied())?);
            }
            if k.rotations.iter().any(|v| v != &k.rotations[0]) {
                channel("rotation", data.track(k.rotations.iter().copied())?);
            }
            if k.scales.iter().any(|v| v != &k.scales[0]) {
                channel("scale", data.track(k.scales.iter().copied())?);
            }
        }
        if channels.is_empty() {
            return Err(ExportError::Animation);
        }
        doc["animations"] = json!([{"name":"Assembly","samplers":samplers,"channels":channels}]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo, import::gltf_animated};

    #[test]
    fn bearing_round_trip_preserves_absolute_time_and_instances() {
        let mut scene = demo::scene().unwrap();
        let mut clip = TransformClip::new(&scene, 24).unwrap();
        for i in 1..=48 {
            demo::animate(&mut scene, i as f32 / 96.);
            clip.push(&scene).unwrap();
        }
        assert_eq!(clip.frames(), 48);
        let (mut decoded, motion) = gltf_animated(&clip.glb().unwrap(), 0).unwrap();
        assert_eq!(motion.duration(), 2.);
        for i in [48, 7, 0, 27] {
            demo::animate(&mut scene, i as f32 / 96.);
            motion.try_pose(&mut decoded, i as f32 / 24.).unwrap();
            assert_eq!(decoded.instances.len(), scene.instances.len());
            for (a, b) in scene.instances.iter().zip(&decoded.instances) {
                assert!(a.transform.abs_diff_eq(b.transform, 2e-5));
            }
        }
    }

    #[test]
    fn changing_topology_and_shear_fail_without_appending_partial_keys() {
        let mut scene = demo::scene().unwrap();
        let mut clip = TransformClip::new(&scene, 30).unwrap();
        let last = scene.instances.last_mut().unwrap();
        last.transform.y_axis.x = 0.5;
        assert!(clip.push(&scene).is_err());
        demo::animate(&mut scene, 0.2);
        clip.push(&scene).unwrap();
        scene.instances.pop();
        assert!(clip.push(&scene).is_err());
        assert_eq!(clip.frames(), 1);
        assert!(clip.tracks.iter().all(|t| t.translations.len() == 2));
    }
}

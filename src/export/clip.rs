//! Bake transform animation while sharing all static vertex and material data.
use super::{Buffers, ExportError, Scene, Value, encode_scene, json, requires_baking};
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
    tracks: Vec<Keys>,
    fps: u32,
}

impl TransformClip {
    /// Capture the first pose.
    pub fn new(scene: &Scene, fps: u32) -> Result<Self, ExportError> {
        if !(1..=240).contains(&fps) {
            return Err(ExportError::Animation);
        }
        let n = scene.instances.iter().filter(|p| p.visible).count();
        if n == 0 {
            return Err(ExportError::Empty);
        }
        let mut result = Self {
            base: scene.clone(),
            tracks: vec![Keys::default(); n],
            fps,
        };
        result.push(scene)?;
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

    /// Append one pose. Deformed meshes and shear require a different representation.
    pub fn push(&mut self, scene: &Scene) -> Result<(), ExportError> {
        scene.validate()?;
        let original = self.base.instances.iter().filter(|p| p.visible);
        let now = scene.instances.iter().filter(|p| p.visible);
        if now.clone().count() != self.tracks.len()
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
        encode_scene(&self.base, Some(self))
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

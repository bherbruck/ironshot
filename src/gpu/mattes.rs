//! Native, coverage-weighted object and material mattes for multilayer EXR.
//!
//! Each camera ray visits every contributing surface front to back. Compute
//! shaders combine all shutter and lens samples before ranking the six most
//! visible objects and materials independently. The CPU receives the ranked
//! IDs and weights for [crate::trace::passes::Passes], without a color pass.
//! [surfaces] traces pinhole center rays for the matching geometry and
//! motion-vector passes independently of the exposure samples.

mod compute;
mod surface;
pub use surface::surfaces;

use super::{GpuError, trace::World};
use crate::{
    Instance, Scene,
    shading::AlphaMode,
    texture::TextureSet,
    trace::passes::{Coverage, View},
};
use compute::{Batch, Pipelines, Tap};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};
use wgpu::{Device, Queue};

fn validate(view: View<'_>) -> Result<(), GpuError> {
    view.scene
        .validate()
        .map_err(|e| GpuError::Validation(e.to_string()))?;
    if !view.camera.is_valid() {
        return Err(GpuError::Validation("invalid matte camera".into()));
    }
    Ok(())
}

fn check_size([width, height]: [u32; 2]) -> Result<(), GpuError> {
    if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) || width * height > 16_777_216
    {
        return Err(GpuError::Limit("matte dimensions exceed pass budget"));
    }
    Ok(())
}

// Keep the path tracer's BVH and sampler layout. Lighting, emitter CDFs
// and non-coverage maps have no bearing on visibility.
fn geometry(scene: &Scene) -> Scene {
    let mut copy = scene.clone();
    copy.lighting = Default::default();
    for instance in &mut copy.instances {
        instance.material.emission = glam::Vec3::ZERO;
        instance.textures = if instance.material.alpha_mode == AlphaMode::Opaque {
            None
        } else {
            instance
                .textures
                .as_ref()
                .and_then(|maps| maps.base_color.clone())
                .map(|map| {
                    Arc::new(TextureSet {
                        base_color: Some(map),
                        ..Default::default()
                    })
                })
        };
    }
    copy
}

/// Return row-major `(object_coverage, material_coverage)` for the same
/// shutter as [crate::trace::passes::Passes::render]. An empty exposure
/// samples the center view. Nonempty exposures use up to 16 weighted poses.
/// One spatial sample uses a pinhole pixel center. With 2–64 samples the
/// shader applies subpixel jitter and the camera's lens setting.
///
/// Supply a stable, nonzero material ID for every visible instance. Instances
/// with the same ID contribute to one matte, even when none would appear in
/// the six largest object contributions. Zero is reserved for the background.
/// Both outputs preserve integer IDs until the EXR writer hashes their names.
///
/// This native call blocks for readback. The device and queue must be a
/// matching pair from the same renderer.
pub fn render(
    device: &Device,
    queue: &Queue,
    size: [u32; 2],
    center: View<'_>,
    exposure: &[(View<'_>, f32)],
    samples: u32,
    material_id: impl Fn(&Instance) -> u32,
) -> Result<(Vec<Coverage>, Vec<Coverage>), GpuError> {
    let [width, height] = size;
    check_size(size)?;
    if !(1..=64).contains(&samples) || exposure.len() > 16 {
        return Err(GpuError::Limit(
            "mattes require 1–64 samples and at most 16 shutter taps",
        ));
    }
    validate(center)?;
    let still = [(center, 1.)];
    let views = if exposure.is_empty() {
        &still[..]
    } else {
        exposure
    };
    let total = views.iter().map(|(_, w)| w).sum::<f32>();
    if total <= 0. || !total.is_finite() || views.iter().any(|(_, w)| *w < 0.) {
        return Err(GpuError::Validation("invalid matte shutter weights".into()));
    }
    if device.limits().max_storage_buffers_per_shader_stage < 6 {
        return Err(GpuError::Limit(
            "matte coverage requires six compute storage buffers",
        ));
    }
    let mut worlds = HashMap::new();
    let mut taps = Vec::new();
    for &(view, weight) in views {
        if weight == 0. {
            continue;
        }
        if !std::ptr::eq(view.camera, center.camera) || !std::ptr::eq(view.scene, center.scene) {
            validate(view)?;
        }
        // Camera-only shutter motion reuses one copy of the geometry.
        let key = std::ptr::from_ref(view.scene);
        let world = match worlds.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let world = World::new(device, queue, &geometry(view.scene), None, false)?;
                entry.insert(Arc::new(world))
            }
        };
        taps.push(Tap::new(
            device,
            view,
            Arc::clone(world),
            weight / total,
            &material_id,
        )?);
    }
    let pipelines = Pipelines::new(device, queue)?;
    let len = width * height;
    let mut output = (
        vec![Coverage::default(); len as usize],
        vec![Coverage::default(); len as usize],
    );
    // Most pixels need only one or two IDs. A crowded pixel requests a
    // wider histogram. Replay only the affected spans. One crowded pixel
    // never reduces the batch size for the rest of the image.
    let mut capacity = 8;
    let mut pending = Vec::from([(0, len)]);
    while !pending.is_empty() {
        let max_count = pending.iter().map(|&(_, n)| n).max().unwrap();
        let batch = Batch::new(device, queue, size, samples, capacity, max_count)?;
        let mut retry = Vec::new();
        for (mut start, len) in pending {
            let end = start + len;
            while start < end {
                let count = batch.record(&pipelines, &taps, start, end - start);
                if let Some(span) = batch.collect(&mut output, start, count)? {
                    retry.push(span);
                }
                start += count;
            }
        }
        pending = retry;
        capacity *= 2;
    }
    Ok(output)
}

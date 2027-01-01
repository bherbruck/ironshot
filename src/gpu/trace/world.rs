//! World-space BVH serialized in depth-first order. Internal nodes carry
//! an escape index, so traversal requires no fixed-size stack in WGSL.
use super::volume::Grids;
use super::{
    Bindings, GpuError, atlas::Atlas, emitters, importance::Distribution, openpbr::Tables,
};
use crate::Scene;
use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Vec3};
use std::sync::Arc;
use wgpu::{
    Buffer, BufferUsages, Device,
    util::{BufferInitDescriptor, DeviceExt},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Triangle {
    p: [f32; 3],
    object: u32,
    e: [f32; 3],
    face: u32,
    f: [f32; 3],
    attributes: u32,
    normals: [[f32; 4]; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Node {
    lo: [f32; 3],
    first: u32,
    hi: [f32; 3],
    end: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Object {
    albedo: [f32; 4],
    emission: [f32; 4],
    surface: [f32; 4],
    axis: [f32; 4],
    medium: [f32; 4],
    glass: [f32; 4],
    keys: [u32; 4],
    maps: [u32; 4],
}

use crate::gpu::light::Light;

fn build(nodes: &mut Vec<Node>, triangles: &mut [Triangle], first: u32) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = -lo;
    for tri in triangles.iter() {
        let p = Vec3::from(tri.p);
        for corner in [p, p + Vec3::from(tri.e), p + Vec3::from(tri.f)] {
            lo = lo.min(corner);
            hi = hi.max(corner);
        }
    }
    let slot = nodes.len();
    nodes.push(Node {
        lo: lo.into(),
        hi: hi.into(),
        first,
        end: first + triangles.len() as u32,
    });
    if triangles.len() <= 4 {
        return;
    }
    let axis = (hi - lo).max_position();
    let mid = triangles.len() / 2;
    let center = |t: &Triangle| t.p[axis] + (t.e[axis] + t.f[axis]) / 3.;
    triangles.select_nth_unstable_by(mid, |a, b| center(a).total_cmp(&center(b)));
    let (left, right) = triangles.split_at_mut(mid);
    build(nodes, left, first);
    build(nodes, right, first + mid as u32);
    nodes[slot].first = u32::MAX;
    nodes[slot].end = nodes.len() as u32;
}

pub(crate) enum Acceleration {
    Bvh(Buffer),
    #[cfg(not(target_arch = "wasm32"))]
    RayQuery(super::hardware::Hardware),
}

impl Acceleration {
    pub fn binding(&self) -> wgpu::BindingResource<'_> {
        match self {
            Self::Bvh(buffer) => buffer.as_entire_binding(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::RayQuery(hardware) => hardware.tlas.as_binding(),
        }
    }
}

pub(crate) struct World {
    scene: Scene,
    pub acceleration: Acceleration,
    pub triangles: Buffer,
    pub objects: Buffer,
    pub lights: Buffer,
    pub atlas: Buffer,
    pub dome: Buffer,
    pub guide: Option<wgpu::TextureView>,
    pub(super) caustics: Option<super::caustics::Map>,
    pub guide_cells: usize,
    pub(super) distribution: Distribution,
    pub(super) emitters: emitters::Table,
    pub dispersive: bool,
    pub adaptive_cards: bool,
    pub iridescent: bool,
    pub scattering: bool,
    pub(super) bindings: Bindings,
    pub(super) volumes: Grids,
    pub alpha: bool,
    pub node_count: u32,
}

fn upload<T: Pod + Zeroable>(
    device: &Device,
    label: &'static str,
    data: &[T],
) -> Result<Buffer, GpuError> {
    let fallback = [T::zeroed()];
    let contents = bytemuck::cast_slice(if data.is_empty() { &fallback } else { data });
    if contents.len() as u64 > device.limits().max_storage_buffer_binding_size {
        return Err(GpuError::Limit(label));
    }
    Ok(device.create_buffer_init(&BufferInitDescriptor {
        label: Some(label),
        contents,
        usage: BufferUsages::STORAGE,
    }))
}

// One RGBE word per texel keeps an 8K lat-long dome within the default
// WebGPU 128 MiB storage binding. The exponent is shared by all channels.
fn rgbe(pixel: Vec3) -> u32 {
    let peak = pixel.max_element();
    if peak == 0. {
        return 0;
    }
    let e = peak.log2().ceil().clamp(-126., 127.);
    let rgb = (pixel / e.exp2() * 255.).round().as_uvec3();
    u32::from_le_bytes([
        rgb.x.min(255) as u8,
        rgb.y.min(255) as u8,
        rgb.z.min(255) as u8,
        (e + 128.) as u8,
    ])
}

fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

/// A cone footprint is smaller than the card only within a slab of
/// half-width sqrt(area / pi) * cot(half spread). Project each instance
/// box onto the panel normal, with a margin for ray offsets. Grid and glass
/// scattering may sample elsewhere. If in doubt use the general shader.
///
/// This selects a proposal, never culls a light. Both MIS directions
/// consult the same specialization, so even a large numerical offset
/// cannot drop an emitter or change the expected radiance.
fn needs_card_footprints(scene: &Scene, volume_events: bool) -> bool {
    scene.lighting.areas.iter().any(|card| {
        let (cot, _) = card.spread_coefficients();
        if cot == 0. {
            return false;
        }
        if volume_events {
            return true;
        }
        let normal = card.normal();
        let width = (card.area() / std::f32::consts::PI).sqrt() * cot;
        scene.instances.iter().filter(|i| i.visible).any(|i| {
            let (lo, hi) = i.mesh.bounds();
            let center = i.transform.transform_point3(lo * 0.5 + hi * 0.5);
            let distance = (center - card.center).dot(normal).abs();
            let axis = Mat3::from_mat4(i.transform).transpose() * normal;
            let radius = axis.abs().dot(hi * 0.5 - lo * 0.5);
            let scale = center
                .abs()
                .max(card.center.abs())
                .max_element()
                .max(radius);
            let nearest = distance - radius - 1e-4 * scale;
            !nearest.is_finite() || nearest <= width
        })
    })
}

impl World {
    pub fn matches(&self, scene: &Scene) -> bool {
        let (a, b) = (&self.scene.lighting, &scene.lighting);
        same(&a.hdri, &b.hdri)
            && a.areas == b.areas
            && a.lights == b.lights
            && a.punctual == b.punctual
            && a.background == b.background
            && a.ambient == b.ambient
            && a.studio == b.studio
            && a.exposure == b.exposure
            && a.tone_map == b.tone_map
            && self.scene.instances.len() == scene.instances.len()
            && self
                .scene
                .instances
                .iter()
                .zip(&scene.instances)
                .all(|(a, b)| {
                    Arc::ptr_eq(&a.mesh, &b.mesh)
                        && same(&a.textures, &b.textures)
                        && a.transform == b.transform
                        && a.id == b.id
                        && a.visible == b.visible
                        && a.material == b.material
                })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(
        device: &Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        previous: Option<&Self>,
        ray_query: bool,
    ) -> Result<Self, GpuError> {
        Self::with_media(
            device,
            queue,
            scene,
            previous,
            ray_query,
            &Bindings::default(),
            &[],
        )
    }

    pub(super) fn with_media(
        device: &Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        previous: Option<&Self>,
        ray_query: bool,
        bindings: &Bindings,
        volumes: &[crate::trace::VolumeGrid],
    ) -> Result<Self, GpuError> {
        if let Some((&index, _)) = bindings.fibers.last_key_value()
            && index >= scene.instances.len()
        {
            return Err(GpuError::Validation(format!(
                "missing fibre instance {index}"
            )));
        }
        if let Some((&index, _)) = bindings.openpbr.last_key_value()
            && index >= scene.instances.len()
        {
            return Err(GpuError::Validation(format!(
                "missing OpenPBR instance {index}"
            )));
        }
        let mut tables = Tables::default();
        let mut triangles = Vec::new();
        let mut objects = Vec::new();
        let mut dispersive = false;
        let mut iridescent = false;
        let mut scattering = false;
        let mut alpha = false;
        let limit = device.limits().max_storage_buffer_binding_size as usize;
        let mut atlas = Atlas::new(limit);
        atlas.grids(volumes)?;
        atlas.ggx_energy()?;
        let mut emission = emitters::Builder::new(scene);
        // Trace geometry is in world space. Check the entire expanded draw
        // before allocating it, so a large instance array can keep previewing.
        let max_triangles = limit / size_of::<Triangle>();
        let count = scene
            .instances
            .iter()
            .filter(|inst| inst.visible)
            .try_fold(0usize, |n, inst| n.checked_add(inst.mesh.indices().len()))
            .filter(|&count| count <= max_triangles)
            .ok_or(GpuError::Limit("world-space triangle buffer"))?;
        triangles
            .try_reserve_exact(count)
            .map_err(|_| GpuError::Limit("world-space triangle allocation"))?;
        for (index, inst) in scene
            .instances
            .iter()
            .enumerate()
            .filter(|(_, i)| i.visible)
        {
            let mesh = &inst.mesh;
            let model = inst.transform;
            let mirrored = model.determinant() < 0.;
            let normal = Mat3::from_mat4(model).inverse().transpose();
            let m = inst.material;
            let cauchy_b = if m.transmission > 0. && m.metallic < 1. {
                m.cauchy_b()
            } else {
                0.
            };
            dispersive |= cauchy_b > 0.;
            // Reuse the volume shader for entry-dependent attenuation.
            // Ordinary scenes can still compile out the second medium stack.
            let thickness = inst
                .textures
                .as_ref()
                .and_then(|set| set.thickness_factor());
            scattering |= (m.scattering > 0. || thickness.is_some()) && m.transmission > 0.;
            let absorption = if thickness == Some(0.) && mesh.uvs().is_some() {
                Vec3::ZERO
            } else {
                m.absorption
            };
            let object = objects.len() as u32;
            let fiber = bindings.fibers.get(&index);
            let layered = bindings.openpbr.get(&index);
            let film = if fiber.is_none() && layered.is_none() {
                atlas.iridescence(inst)?
            } else {
                0
            };
            iridescent |= film != 0;
            let (mut keys, mut maps) = atlas.maps(inst, film)?;
            // Both opaque overrides replace subsurface scattering. The
            // negative values distinguish them from its [0, 1] weight.
            let surface_kind = if let Some(&model) = fiber {
                // The strand frame replaces the normal map. Reuse its
                // scale lane for an exact integer offset into the atlas.
                keys[1] = 0;
                keys[2] = atlas.fiber(inst, index, model)?;
                -1.
            } else if let Some(&finish) = layered {
                let textured = maps[1] != 0 && mesh.uvs().is_some();
                maps[3] = tables.pack(&mut atlas, index, &m, finish, textured)?;
                -2.
            } else {
                m.subsurface
            };
            if m.alpha_mode != crate::shading::AlphaMode::Opaque {
                alpha = true;
                // Preserve the tangent bit in the low lane. Opaque objects
                // need no extra storage, even in mixed scenes.
                let offset = atlas.offset(2)?;
                if offset > u32::MAX / 2 {
                    return Err(GpuError::Limit("alpha record offset"));
                }
                keys[3] |= offset << 1;
                atlas
                    .data
                    .extend(super::super::coverage(m).map(f32::to_bits));
            }
            objects.push(Object {
                albedo: m.albedo.extend(m.metallic).into(),
                emission: m.emission.extend(m.roughness).into(),
                surface: [m.base_ior, m.clearcoat, m.coat_roughness, m.coat_ior],
                axis: m.tangent.extend(m.anisotropy).into(),
                medium: [surface_kind, m.scattering, m.phase_g, cauchy_b],
                glass: absorption.extend(m.transmission).into(),
                keys,
                maps,
            });
            for (i, mut indices) in mesh.indices().iter().copied().enumerate() {
                // Preserve the exterior of mirrored CAD solids. Apply the
                // permutation to normals, UVs and tangent attributes too.
                if mirrored {
                    indices.swap(1, 2);
                }
                let [p, b, c] =
                    indices.map(|j| model.transform_point3(mesh.positions()[j as usize]));
                let (e, f) = (b - p, c - p);
                if !e.cross(f).length_squared().is_normal() {
                    if ray_query {
                        // Hardware ignores degenerate faces, but still
                        // counts their slots in the mesh primitive index.
                        triangles.push(Triangle::zeroed());
                    }
                    continue;
                }
                let mut normals = mesh.normals().map_or([[0.; 4]; 3], |ns| {
                    indices.map(|j| (normal * ns[j as usize]).extend(0.).into())
                });
                if ray_query && mirrored {
                    normals[2][3] = 1.;
                }
                if m.alpha_mode == crate::shading::AlphaMode::Blend {
                    // Keep the original ordinal through BVH sorting. Distinct
                    // layers of the same labeled CAD face need independent draws.
                    let ordinal = (i + 1) as f32;
                    normals[2][3] = if mirrored { ordinal } else { -ordinal };
                }
                if m.emission.max_element() > 0. {
                    let cells = emission.push(inst, indices, 0.5 * e.cross(f).length())?;
                    // These spare lanes follow the triangle through BVH sorting.
                    // All integer cell offsets below 2^23 fit exactly in f32.
                    normals[0][3] = cells.first as f32;
                    normals[1][3] = cells.side as f32;
                }
                triangles.push(Triangle {
                    p: p.into(),
                    e: e.into(),
                    f: f.into(),
                    object,
                    face: mesh.face(i),
                    attributes: if fiber.is_some() {
                        atlas.fiber_triangle(inst, indices)?
                    } else {
                        atlas.attributes(inst, indices)?
                    },
                    normals,
                });
            }
        }
        let mut nodes = Vec::new();
        let acceleration = match ray_query {
            #[cfg(not(target_arch = "wasm32"))]
            true => {
                let cache = match previous.map(|w| &w.acceleration) {
                    Some(Acceleration::RayQuery(hardware)) => Some(hardware),
                    _ => None,
                };
                Acceleration::RayQuery(super::hardware::Hardware::build(
                    device, queue, scene, cache,
                )?)
            }
            _ => {
                if !triangles.is_empty() {
                    build(&mut nodes, &mut triangles, 0);
                }
                Acceleration::Bvh(upload(device, "trace BVH", &nodes)?)
            }
        };
        let emitters = emission.upload(
            device,
            queue,
            triangles.iter().map(|t| emitters::Cells {
                first: t.normals[0][3] as usize,
                side: t.normals[1][3] as usize,
            }),
        )?;
        let lights = Light::all(&scene.lighting);
        // Rebuilding an animated assembly's BVH must not re-upload a
        // potentially much larger static panorama or rebuild its CDFs.
        let sky = &scene.lighting.hdri;
        let (dome, distribution) =
            if let Some(old) = previous.filter(|w| same(&w.scene.lighting.hdri, sky)) {
                (old.dome.clone(), old.distribution.clone())
            } else {
                let mut pixels = Vec::new();
                if let Some(hdri) = sky {
                    if hdri.pixels().len() > limit / 4 {
                        return Err(GpuError::Limit("HDR panorama"));
                    }
                    pixels.extend(hdri.pixels().iter().copied().map(rgbe));
                }
                let buffer = upload(device, "trace HDR dome", &pixels)?;
                drop(pixels);
                (buffer, Distribution::new(device, queue, sky.as_deref())?)
            };
        Ok(Self {
            emitters,
            guide: None,
            caustics: None,
            guide_cells: 0,
            bindings: bindings.clone(),
            volumes: volumes.to_vec(),
            adaptive_cards: needs_card_footprints(scene, scattering || !volumes.is_empty()),
            dispersive,
            iridescent,
            scattering,
            alpha,
            distribution,
            atlas: upload(device, "trace texture atlas", &atlas.data)?,
            dome,
            scene: scene.clone(),
            acceleration,
            node_count: nodes.len() as u32,
            triangles: upload(device, "trace triangles", &triangles)?,
            objects: upload(device, "trace objects", &objects)?,
            lights: upload(device, "trace lights", &lights)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo, product::Rig, shading::AreaLight};

    #[test]
    fn footprint_selection_uses_visible_bounds_and_volume_support() {
        let mut scene = demo::scene().unwrap();
        Rig::Strip.apply(&mut scene);
        assert!(!needs_card_footprints(&scene, true));
        Rig::Focus.apply(&mut scene);
        assert!(needs_card_footprints(&scene, true));
        for i in 0..96 {
            demo::animate(&mut scene, i as f32 / 96.);
            assert!(!needs_card_footprints(&scene, false), "focus pose {i}");
        }
        let disk = AreaLight::ellipse(Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::ONE).with_spread(0.1);
        scene.lighting.areas = vec![disk];
        assert!(needs_card_footprints(&scene, false));
        scene.lighting.areas[0].center = Vec3::Z * 1000.;
        assert!(!needs_card_footprints(&scene, false));
        scene.lighting.areas[0].spread = 1e-5;
        assert!(needs_card_footprints(&scene, false));
    }
}

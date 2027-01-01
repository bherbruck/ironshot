//! Pinhole geometry extraction and reprojection into adjacent poses.
//! Keep the original mesh ordinal separate from the application's face key.
use super::{GpuError, View, World, check_size, compute, validate};
use crate::{AlphaMode, Instance, Mesh, gpu::atlas::Atlas, trace::passes::Surface};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3};
use std::{collections::HashMap, sync::Arc};
use wgpu::{Buffer, BufferUsages, Device, Queue, util::DeviceExt};

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Pose {
    project: [f32; 16],
    offsets: [u32; 4],
    params: [f32; 4],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Part {
    keys: [u32; 4],
    emission: [f32; 4],
    previous: Pose,
    following: Pose,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Pixel {
    keys: [u32; 4],
    bary: [f32; 3],
    depth: f32,
    position: [f32; 3],
    roughness: f32,
    normal: [f32; 3],
    metallic: f32,
    albedo: [f32; 4],
    emission: [f32; 4],
    uv: [f32; 2],
    valid: u32,
    padding: u32,
    motion: [f32; 4],
}

impl From<Pixel> for Surface {
    fn from(p: Pixel) -> Self {
        let [part, face, triangle, _] = p.keys;
        let [x, y, u, v] = p.motion;
        Self {
            part,
            face,
            triangle,
            barycentric: p.bary.into(),
            position: p.position.into(),
            normal: p.normal.into(),
            uv: p.uv.into(),
            albedo: Vec3::from_slice(&p.albedo),
            emission: Vec3::from_slice(&p.emission),
            roughness: p.roughness,
            metallic: p.metallic,
            depth: p.depth,
            previous: Vec2::new(x, y),
            next: Vec2::new(u, v),
            valid: [p.valid & 1 != 0, p.valid & 2 != 0],
        }
    }
}

struct Neighbor<'a> {
    instances: HashMap<u32, &'a Instance>,
    projection: Mat4,
}

impl<'a> Neighbor<'a> {
    fn new(view: View<'a>, aspect: f32) -> Result<Self, GpuError> {
        validate(view)?;
        let instances = view
            .scene
            .instances
            .iter()
            .filter(|i| i.visible)
            .map(|i| (i.id, i))
            .collect();
        let camera = view.camera;
        let mut projection = camera.view_projection(aspect);
        // Replace clip Z with the distance to the eye plane. Off-screen
        // points remain useful for motion blur, even outside near and far.
        let forward = camera.forward();
        projection.x_axis.z = forward.x;
        projection.y_axis.z = forward.y;
        projection.z_axis.z = forward.z;
        projection.w_axis.z = -camera.eye.dot(forward);
        Ok(Self {
            instances,
            projection,
        })
    }
}

// Shared geometry stays indexed. The first dispatch reads face labels
// from this buffer. The second binds it as the texture atlas, including
// the neighboring UV streams and each pose's own alpha settings.
struct Streams {
    atlas: Atlas,
    meshes: HashMap<*const Mesh, [u32; 3]>,
    labeled: HashMap<*const Mesh, (u32, Arc<Mesh>)>,
}

impl Streams {
    fn new(limit: usize) -> Self {
        Self {
            atlas: Atlas::new(limit),
            meshes: HashMap::new(),
            labeled: HashMap::new(),
        }
    }

    fn labels(&mut self, instance: &mut Instance) -> Result<u32, GpuError> {
        let Some(faces) = instance.mesh.face_labels() else {
            return Ok(0);
        };
        let key = Arc::as_ptr(&instance.mesh);
        if let Some((offset, mesh)) = self.labeled.get(&key) {
            instance.mesh = mesh.clone();
            return Ok(*offset);
        }
        let offset = self.atlas.offset(faces.len())?;
        self.atlas.data.extend_from_slice(faces);
        // The trace BVH permutes triangles and removes degenerate faces.
        // Store the source ordinal in its integer face slot, preserving
        // every bit even when CAD labels repeat.
        let ordinals = (0..faces.len() as u32).collect();
        let mesh = instance
            .mesh
            .as_ref()
            .clone()
            .with_faces(ordinals)
            .map_err(|e| GpuError::Validation(e.to_string()))?;
        instance.mesh = Arc::new(mesh);
        self.labeled.insert(key, (offset, instance.mesh.clone()));
        Ok(offset)
    }

    fn pose(
        &mut self,
        source: &Instance,
        neighbor: Option<&Neighbor<'_>>,
    ) -> Result<Pose, GpuError> {
        let Some(neighbor) = neighbor else {
            return Ok(Pose::zeroed());
        };
        let Some(&target) = neighbor.instances.get(&source.id) else {
            return Ok(Pose::zeroed());
        };
        let mesh = &target.mesh;
        if !Arc::ptr_eq(mesh, &source.mesh) && mesh.indices() != source.mesh.indices() {
            return Ok(Pose::zeroed());
        }
        let atlas = &mut self.atlas;
        let streams = self.meshes.entry(Arc::as_ptr(mesh)).or_default();
        if streams[0] == 0 {
            streams[0] = atlas.offset(mesh.indices().len() * 3)?;
            atlas.data.extend_from_slice(mesh.indices().as_flattened());
            streams[1] = atlas.offset(mesh.positions().len() * 3)?;
            for p in mesh.positions() {
                atlas.data.extend(p.to_array().map(f32::to_bits));
            }
        }
        let map = if target.material.alpha_mode == AlphaMode::Opaque {
            None
        } else {
            target
                .textures
                .as_ref()
                .and_then(|set| set.base_color.as_ref())
        };
        let sampler = atlas.sampler(map)?;
        if sampler != 0 && streams[2] == 0 {
            let uv = mesh
                .uvs()
                .ok_or_else(|| GpuError::Validation("missing motion UVs".into()))?;
            streams[2] = atlas.offset(uv.len() * 2)?;
            for st in uv {
                atlas.data.extend(st.to_array().map(f32::to_bits));
            }
        }
        let [opacity, cutoff] = crate::gpu::coverage(target.material);
        Ok(Pose {
            project: (neighbor.projection * target.transform).to_cols_array(),
            offsets: [streams[0], streams[1], streams[2], sampler],
            params: [opacity, cutoff, 0., 0.],
        })
    }
}

struct Data {
    world: World,
    parts: Buffer,
    atlas: Buffer,
}

impl Data {
    fn new(
        device: &Device,
        queue: &Queue,
        center: View<'_>,
        neighbors: &[Option<Neighbor<'_>>; 2],
        limit: usize,
    ) -> Result<Self, GpuError> {
        let mut scene = center.scene.clone();
        scene.lighting = Default::default();
        let mut parts = Vec::new();
        let mut streams = Streams::new(limit);
        for part in scene.instances.iter_mut().filter(|i| i.visible) {
            if parts.len() >= limit / size_of::<Part>() {
                return Err(GpuError::Limit("surface instance data"));
            }
            let previous = streams.pose(part, neighbors[0].as_ref())?;
            let following = streams.pose(part, neighbors[1].as_ref())?;
            let labels = streams.labels(part)?;
            parts.push(Part {
                keys: [labels, u32::from(part.transform.determinant() < 0.), 0, 0],
                emission: part.material.emission.extend(0.).into(),
                previous,
                following,
            });
            // Emission is a raw data channel here. Do not build light
            // distributions. Request a UV stream even for unpainted meshes.
            part.material.emission = Vec3::ZERO;
            if part.mesh.uvs().is_some() && part.textures.is_none() {
                part.textures = Some(Arc::default());
            }
        }
        if parts.is_empty() {
            parts.push(Part::zeroed());
        }
        let upload = |label, data| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: data,
                usage: BufferUsages::STORAGE,
            })
        };
        let parts = upload("Surface instance data", bytemuck::cast_slice(&parts));
        let atlas = upload(
            "Face labels and neighboring poses",
            bytemuck::cast_slice(&streams.atlas.data),
        );
        drop(streams);
        let world = World::new(device, queue, &scene, None, false)?;
        Ok(Self {
            world,
            parts,
            atlas,
        })
    }
}

/// Trace one pinhole sample per pixel on a native GPU. The returned surfaces
/// correspond to the nearest positive-coverage hit. Distances use world units,
/// motion uses pixels with Y increasing downwards, and UVs are untransformed.
///
/// A neighboring pose must retain the part ID and triangle topology. Its
/// material must have positive coverage at the corresponding point,
/// and that point must lie in front of the neighboring camera. As with CPU
/// [crate::trace::passes::Passes], other objects do not invalidate motion.
///
/// Use [super::render] separately for filtered object and material coverage.
/// The device and queue must belong together. This call blocks for readback.
pub fn surfaces(
    device: &Device,
    queue: &Queue,
    size: [u32; 2],
    center: View<'_>,
    previous: Option<View<'_>>,
    next: Option<View<'_>>,
) -> Result<Vec<Surface>, GpuError> {
    check_size(size)?;
    validate(center)?;
    let [width, height] = size;
    let aspect = width as f32 / height as f32;
    let neighbors = [
        previous
            .map(|view| Neighbor::new(view, aspect))
            .transpose()?,
        next.map(|view| Neighbor::new(view, aspect)).transpose()?,
    ];
    let limits = device.limits();
    if limits.max_storage_buffers_per_shader_stage < 7 {
        return Err(GpuError::Limit(
            "surface passes require seven compute storage buffers",
        ));
    }
    let limit = limits
        .max_storage_buffer_binding_size
        .min(limits.max_buffer_size);
    let stride = size_of::<Pixel>() as u64;
    let len = width * height;
    let count = ((limit.min(32 << 20) / stride) as u32)
        .min(
            limits
                .max_compute_workgroups_per_dimension
                .saturating_mul(64),
        )
        .min(len);
    if count == 0 || limit < size_of::<Part>() as u64 {
        return Err(GpuError::Limit("surface output storage"));
    }
    let Data {
        world,
        parts,
        atlas,
    } = Data::new(device, queue, center, &neighbors, limit as usize)?;
    let [trace, project] = compute::kernels(device, ["trace_surfaces", "reproject"])?;
    let buffer = |label, usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: stride * u64::from(count),
            usage,
            mapped_at_creation: false,
        })
    };
    let output = buffer(
        "Surface attributes",
        BufferUsages::STORAGE | BufferUsages::COPY_SRC,
    );
    let staging = buffer(
        "Surface readback",
        BufferUsages::COPY_DST | BufferUsages::MAP_READ,
    );
    let mut camera = *center.camera;
    camera.lens_radius = 0.;
    camera.focus_distance = Some(1.);
    let mut surfaces = Vec::with_capacity(len as usize);
    use compute::binding;
    for start in (0..len).step_by(count as usize) {
        let n = (len - start).min(count);
        let globals = compute::globals(
            device,
            camera,
            size,
            [0, world.node_count, start, 0],
            [1, n],
            1.,
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        compute::dispatch(
            device,
            &mut encoder,
            &trace,
            &[
                binding(0, &globals),
                binding(1, &world.objects),
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: world.acceleration.binding(),
                },
                binding(4, &world.triangles),
                binding(9, &world.atlas),
                binding(16, &parts),
                binding(17, &atlas),
                binding(18, &output),
            ],
            n,
        );
        if previous.is_some() || next.is_some() {
            compute::dispatch(
                device,
                &mut encoder,
                &project,
                &[
                    binding(0, &globals),
                    binding(9, &atlas),
                    binding(16, &parts),
                    binding(18, &output),
                ],
                n,
            );
        }
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, u64::from(n) * stride);
        queue.submit([encoder.finish()]);
        compute::read(device, &staging, n, |pixels: &[Pixel]| {
            surfaces.extend(pixels.iter().copied().map(Surface::from))
        })?;
    }
    Ok(surfaces)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, Material, Scene};
    use glam::vec3;

    #[test]
    fn repeated_face_labels_share_one_remap_without_changing_the_source() {
        let mesh = Mesh::new(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            vec![[0, 0, 0], [0, 1, 2]],
        )
        .unwrap()
        .with_faces(vec![u32::MAX; 2])
        .unwrap();
        let original = Instance::new(mesh, Material::default());
        let mut first = original.clone();
        let mut second = original.clone();
        let mut streams = Streams::new(12);
        assert_eq!(streams.labels(&mut first).unwrap(), 1);
        assert_eq!(streams.labels(&mut second).unwrap(), 1);
        assert!(Arc::ptr_eq(&first.mesh, &second.mesh));
        assert_eq!(original.mesh.face_labels(), Some([u32::MAX; 2].as_slice()));
        assert_eq!(first.mesh.face_labels(), Some([0, 1].as_slice()));
        assert_eq!(streams.atlas.data, [0, u32::MAX, u32::MAX]);
    }

    #[test]
    fn motion_matrix_matches_unclipped_camera_projection_in_both_modes() {
        let camera = Camera {
            eye: vec3(1., 2., 3.),
            target: Vec3::ZERO,
            ..Default::default()
        };
        let mut scene = Scene::default();
        let mesh = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]]).unwrap();
        let model =
            Mat4::from_translation(vec3(-0.5, 0.7, 0.)) * Mat4::from_scale(vec3(-1.8, 1.2, 1.));
        scene.push(Instance::new(mesh, Material::default()).with_transform(model));
        let mut streams = Streams::new(64);
        for camera in [camera, camera.orthographic()] {
            let view = Neighbor::new(View::new(&scene, &camera), 1.7).unwrap();
            let pose = streams.pose(&scene.instances[0], Some(&view)).unwrap();
            assert_eq!(pose.offsets, [1, 4, 0, 0]);
            let local = vec3(0.2, 0.7, 0.);
            let clip = Mat4::from_cols_array(&pose.project) * local.extend(1.);
            let projected = camera
                .rays(1.7)
                .project(model.transform_point3(local))
                .unwrap();
            let uv = Vec2::splat(0.5) + Vec2::new(clip.x, -clip.y) * (0.5 / clip.w);
            assert!(uv.abs_diff_eq(projected.uv, 2e-6));
            assert!((clip.z - projected.depth).abs() < 2e-6);
            let behind = model.inverse() * (camera.eye - camera.forward()).extend(1.);
            assert!((Mat4::from_cols_array(&pose.project) * behind).z < 0.);
        }
        assert_eq!(streams.atlas.data.len(), 13);
    }
}

//! Native ray traversal. One BLAS per visible immutable mesh and a
//! fresh TLAS for scene changes. The path integrator remains shared.
use super::GpuError;
use crate::{Mesh, Scene};
use std::{collections::HashMap, sync::Arc};
use wgpu::{
    AccelerationStructureFlags as Flags, AccelerationStructureUpdateMode as Mode, Blas, Device,
    util::{BufferInitDescriptor, DeviceExt},
};

pub(super) fn supported(features: wgpu::Features, limits: &wgpu::Limits) -> bool {
    features.contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
        && limits.max_acceleration_structures_per_shader_stage > 0
        && limits.max_blas_geometry_count > 0
        && limits.max_blas_primitive_count > 0
        && limits.max_tlas_instance_count > 0
}

pub(super) fn request(adapter: &wgpu::Adapter, desc: &mut wgpu::DeviceDescriptor<'_>) -> bool {
    let limits = adapter.limits();
    if !supported(adapter.features(), &limits) {
        return false;
    }
    desc.required_features |= wgpu::Features::EXPERIMENTAL_RAY_QUERY;
    desc.required_limits = desc
        .required_limits
        .clone()
        .using_acceleration_structure_values(limits);
    // SAFETY: This explicit opt-in acknowledges wgpu's experimental API
    // risks, including possible soundness bugs. Report any such bugs to
    // gfx-rs/wgpu. Only request ray queries when advertised by the adapter.
    #[allow(unsafe_code)]
    unsafe {
        desc.experimental_features = wgpu::ExperimentalFeatures::enabled();
    }
    true
}

pub(crate) struct Hardware {
    pub tlas: wgpu::Tlas,
    // The enclosing World retains Arc<Mesh> for every key. Looking up an
    // address in the current or previous World cannot alias a freed mesh.
    pub meshes: HashMap<usize, Blas>,
}

impl Hardware {
    pub fn build(
        device: &Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        previous: Option<&Self>,
    ) -> Result<Self, GpuError> {
        let visible = scene.instances.iter().filter(|i| i.visible);
        let count = visible.clone().count();
        if count > device.limits().max_tlas_instance_count as usize {
            return Err(GpuError::Limit("ray query instances"));
        }
        let mut tlas = device.create_tlas(&wgpu::CreateTlasDescriptor {
            label: Some("Assembly"),
            max_instances: count.max(1) as u32,
            flags: Flags::PREFER_FAST_TRACE,
            update_mode: Mode::Build,
        });
        let mut meshes = HashMap::new();
        let mut first = 0usize;
        let mut encoder = device.create_command_encoder(&Default::default());
        for (i, inst) in visible.enumerate() {
            if first > 0xff_ffff {
                return Err(GpuError::Limit("24-bit ray query triangle offset"));
            }
            let key = Arc::as_ptr(&inst.mesh).addr();
            let blas = match meshes.entry(key) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let reused = previous.and_then(|h| h.meshes.get(&key));
                    entry.insert(match reused {
                        Some(blas) => blas.clone(),
                        None => build_mesh(device, &mut encoder, &inst.mesh)?,
                    })
                }
            };
            let rows = inst.transform.transpose().to_cols_array();
            tlas[i] = Some(wgpu::TlasInstance::new(
                blas,
                rows[..12].try_into().unwrap(),
                first as u32,
                0xff,
            ));
            first += inst.mesh.indices().len();
        }
        encoder.build_acceleration_structures([], [&tlas]);
        // Submit the build separately. A host may discard its frame encoder
        // and still reuse this cache on its next call to encode.
        queue.submit([encoder.finish()]);
        Ok(Self { tlas, meshes })
    }
}

fn build_mesh(
    device: &Device,
    encoder: &mut wgpu::CommandEncoder,
    mesh: &Mesh,
) -> Result<Blas, GpuError> {
    let limits = device.limits();
    let vertices = mesh.positions();
    let faces = mesh.indices();
    if faces.len() > limits.max_blas_primitive_count as usize
        || faces.len() > u32::MAX as usize / 3
        || vertices.len() > u32::MAX as usize
        || std::mem::size_of_val(vertices) as u64 > limits.max_buffer_size
        || std::mem::size_of_val(faces) as u64 > limits.max_buffer_size
    {
        return Err(GpuError::Limit("ray query mesh"));
    }
    let size = wgpu::BlasTriangleGeometrySizeDescriptor {
        vertex_format: wgpu::VertexFormat::Float32x3,
        vertex_count: vertices.len() as u32,
        index_format: Some(wgpu::IndexFormat::Uint32),
        index_count: Some(3 * faces.len() as u32),
        flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
    };
    let blas = device.create_blas(
        &wgpu::CreateBlasDescriptor {
            label: Some("Mesh"),
            flags: Flags::PREFER_FAST_TRACE,
            update_mode: Mode::Build,
        },
        wgpu::BlasGeometrySizeDescriptors::Triangles {
            descriptors: vec![size.clone()],
        },
    );
    let upload = |label, contents: &[u8]| {
        device.create_buffer_init(&BufferInitDescriptor {
            label: Some(label),
            contents,
            usage: wgpu::BufferUsages::BLAS_INPUT,
        })
    };
    let positions: Vec<_> = vertices.iter().map(|v| v.to_array()).collect();
    let vertex_buffer = upload("Mesh positions", bytemuck::cast_slice(&positions));
    let indices = upload("Mesh indices", bytemuck::cast_slice(faces));
    let geometry = wgpu::BlasTriangleGeometry {
        size: &size,
        vertex_buffer: &vertex_buffer,
        first_vertex: 0,
        vertex_stride: 12,
        index_buffer: Some(&indices),
        first_index: Some(0),
        transform_buffer: None,
        transform_buffer_offset: None,
    };
    encoder.build_acceleration_structures(
        [&wgpu::BlasBuildEntry {
            blas: &blas,
            geometry: wgpu::BlasGeometries::TriangleGeometries(vec![geometry]),
        }],
        [],
    );
    Ok(blas)
}

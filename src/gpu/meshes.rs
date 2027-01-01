//! Device-local vertex buffers shared by instances of the same immutable mesh.

use super::GpuError;
use crate::{Mesh, Scene};
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    sync::{Arc, Weak},
};

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    face: u32,
}

pub(super) fn layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Uint32];
    wgpu::VertexBufferLayout {
        array_stride: size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRIBUTES,
    }
}

struct Resident {
    // Keep the Arc allocation address unique for the lifetime of its cache entry,
    // without keeping the mesh's CPU-side vertex and index arrays alive.
    _owner: Weak<Mesh>,
    buffer: wgpu::Buffer,
    count: u32,
}

impl Resident {
    fn upload(device: &wgpu::Device, mesh: &Arc<Mesh>) -> Result<Self, GpuError> {
        let count = u32::try_from(mesh.indices().len())
            .ok()
            .and_then(|n| n.checked_mul(3))
            .ok_or(GpuError::Limit("mesh vertex count"))?;
        let size = u64::from(count) * size_of::<Vertex>() as u64;
        if size > device.limits().max_buffer_size || size > isize::MAX as u64 {
            return Err(GpuError::Limit("mesh vertex buffer size"));
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Ironshot mesh vertices"),
            size,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: true,
        });
        // Expand directly into the mapped range. A shared indexed vertex can
        // carry a different CAD face label or flat normal on each triangle.
        {
            let mut mapped = buffer
                .get_mapped_range_mut(..)
                .map_err(|_| GpuError::Limit("mesh vertex buffer mapping"))?;
            for (i, &indices) in mesh.indices().iter().enumerate() {
                let p = indices.map(|index| mesh.positions()[index as usize]);
                let normals = match mesh.normals() {
                    Some(ns) => indices.map(|index| ns[index as usize]),
                    None => [(p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero(); 3],
                };
                let face = mesh.face(i);
                let triangle = [0, 1, 2].map(|corner| Vertex {
                    position: p[corner].to_array(),
                    normal: normals[corner].to_array(),
                    face,
                });
                let bytes = bytemuck::bytes_of(&triangle);
                let offset = i * bytes.len();
                mapped
                    .slice(offset..offset + bytes.len())
                    .copy_from_slice(bytes);
            }
        }
        buffer.unmap();
        Ok(Self {
            _owner: Arc::downgrade(mesh),
            buffer,
            count,
        })
    }
}

fn key(mesh: &Arc<Mesh>) -> usize {
    Arc::as_ptr(mesh).addr()
}

#[derive(Default)]
pub(super) struct MeshCache {
    buffers: HashMap<usize, Resident>,
    visible: HashSet<usize>,
}

impl MeshCache {
    pub(super) fn len(&self) -> usize {
        self.buffers.len()
    }

    pub(super) fn prepare(&mut self, device: &wgpu::Device, scene: &Scene) -> Result<(), GpuError> {
        if scene.instances.len() > u32::MAX as usize {
            return Err(GpuError::Limit("scene instance count"));
        }
        let meshes = scene
            .instances
            .iter()
            .filter(|item| item.visible)
            .map(|item| &item.mesh);
        // Release stale buffers before allocating replacements, especially when
        // switching between two large assemblies.
        self.visible.clear();
        self.visible.extend(meshes.clone().map(key));
        self.buffers.retain(|id, _| self.visible.contains(id));
        for mesh in meshes {
            if let Entry::Vacant(entry) = self.buffers.entry(key(mesh)) {
                entry.insert(Resident::upload(device, mesh)?);
            }
        }
        Ok(())
    }

    pub(super) fn buffer(&self, mesh: &Arc<Mesh>) -> &wgpu::Buffer {
        &self.buffers[&key(mesh)].buffer
    }

    pub(super) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, scene: &Scene) {
        // Preserve scene order and first-instance indexing, including gaps for
        // hidden parts. Only contiguous equal meshes may share a draw call.
        let mut first = 0;
        let draw = |i: &crate::Instance| {
            i.visible && i.material.alpha_mode != crate::shading::AlphaMode::Blend
        };
        for run in scene
            .instances
            .chunk_by(|a, b| draw(a) == draw(b) && (!draw(a) || Arc::ptr_eq(&a.mesh, &b.mesh)))
        {
            let end = first + run.len() as u32;
            if draw(&run[0]) {
                let resident = &self.buffers[&key(&run[0].mesh)];
                pass.set_vertex_buffer(0, resident.buffer.slice(..));
                pass.draw(0..resident.count, first..end);
            }
            first = end;
        }
    }
}

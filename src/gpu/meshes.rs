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
    chunks: Vec<Chunk>,
}

struct Chunk {
    buffer: wgpu::Buffer,
    count: u32,
}

impl Resident {
    fn upload(device: &wgpu::Device, mesh: &Arc<Mesh>) -> Result<Self, GpuError> {
        // Split at complete faces, retaining mesh-wide labels. Mapping the
        // entire expanded mesh at once can exceed the browser's buffer limit.
        const FACE_BYTES: usize = size_of::<[Vertex; 3]>();
        let limit = device.limits().max_buffer_size.min(64 << 20) as usize / FACE_BYTES;
        if limit == 0 {
            return Err(GpuError::Limit("mesh vertex buffer size"));
        }
        let mut chunks = Vec::with_capacity(mesh.indices().len().div_ceil(limit));
        // Amortize calls across the Wasm/JS boundary with bounded scratch.
        let mut scratch = Vec::with_capacity(mesh.indices().len().min(4096));
        for (part, faces) in mesh.indices().chunks(limit).enumerate() {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Ironshot mesh vertices"),
                size: (faces.len() * FACE_BYTES) as u64,
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: true,
            });
            {
                let mut mapped = buffer
                    .get_mapped_range_mut(..)
                    .map_err(|_| GpuError::Limit("mesh vertex buffer mapping"))?;
                let mut offset = 0;
                for batch in faces.chunks(4096) {
                    let first = part * limit + offset / FACE_BYTES;
                    scratch.clear();
                    scratch.extend(batch.iter().enumerate().map(|(i, &indices)| {
                        let p = indices.map(|index| mesh.positions()[index as usize]);
                        let normals = match mesh.normals() {
                            Some(ns) => indices.map(|index| ns[index as usize]),
                            None => [(p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero(); 3],
                        };
                        let face = mesh.face(first + i);
                        [0, 1, 2].map(|corner| Vertex {
                            position: p[corner].to_array(),
                            normal: normals[corner].to_array(),
                            face,
                        })
                    }));
                    let bytes = bytemuck::cast_slice(&scratch);
                    mapped
                        .slice(offset..offset + bytes.len())
                        .copy_from_slice(bytes);
                    offset += bytes.len();
                }
            }
            buffer.unmap();
            chunks.push(Chunk {
                buffer,
                count: (faces.len() * 3) as u32,
            });
        }
        Ok(Self {
            _owner: Arc::downgrade(mesh),
            chunks,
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

    pub(super) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, scene: &Scene, blended: bool) {
        // Preserve scene order and first-instance indexing, including gaps for
        // hidden parts. Only contiguous equal meshes may share a draw call.
        let mut first = 0;
        let draw = |i: &crate::Instance| {
            i.visible && (i.material.alpha_mode == crate::shading::AlphaMode::Blend) == blended
        };
        for run in scene
            .instances
            .chunk_by(|a, b| draw(a) == draw(b) && (!draw(a) || Arc::ptr_eq(&a.mesh, &b.mesh)))
        {
            let end = first + run.len() as u32;
            if draw(&run[0]) {
                let resident = &self.buffers[&key(&run[0].mesh)];
                // Keep instance order at coplanar ties and for blending.
                let step = if resident.chunks.len() == 1 {
                    run.len()
                } else {
                    1
                };
                for start in (first..end).step_by(step) {
                    for chunk in &resident.chunks {
                        pass.set_vertex_buffer(0, chunk.buffer.slice(..));
                        pass.draw(0..chunk.count, start..start + step as u32);
                    }
                }
            }
            first = end;
        }
    }
}

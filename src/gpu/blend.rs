//! Sorted source-over blending for the preview. Draw opaque and masked
//! surfaces first. Draw positive-coverage layers back to front, updating
//! depth and picking keys, then grade the composited linear image once.
use super::{COLOR, GpuError, LINEAR, meshes::MeshCache, pipeline, texture};
use crate::{Camera, Scene, shading::AlphaMode};
use std::ops::Range;
use wgpu::{Device, RenderPipeline, TextureView, util::DeviceExt};

pub(super) struct Layers {
    pub draw: RenderPipeline,
    resolve: RenderPipeline,
    pub accumulation: wgpu::Texture,
}

impl Layers {
    pub fn new(device: &Device, module: &wgpu::ShaderModule, size: wgpu::Extent3d) -> Self {
        let resolve = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Grade transparent preview"),
            layout: None,
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("composite"),
                compilation_options: Default::default(),
                targets: &[COLOR, LINEAR].map(|format| {
                    Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })
                }),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            draw: pipeline::create(device, module, true),
            resolve,
            accumulation: texture(device, size, LINEAR),
        }
    }

    pub fn display(
        &self,
        device: &Device,
        encoder: &mut wgpu::CommandEncoder,
        globals: &wgpu::Buffer,
        source: &TextureView,
        targets: [&TextureView; 2],
    ) {
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Composited linear image"),
            layout: &self.resolve.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(source),
                },
            ],
        });
        let outputs = targets.map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Resolve preview"),
            color_attachments: &outputs,
            ..Default::default()
        });
        pass.set_pipeline(&self.resolve);
        pass.set_bind_group(0, &bindings, &[]);
        pass.draw(0..3, 0..1);
    }
}

// Triangle sorting handles objects nested inside each other and both
// sides of a transparent solid. Centroids approximate intersecting sheets.
struct Triangle {
    distance: f32,
    instance: u32,
    vertex: u32,
}

pub(super) struct Order {
    indices: wgpu::Buffer,
    runs: Vec<(u32, Range<u32>)>,
}

impl Order {
    pub fn new(device: &Device, scene: &Scene, camera: &Camera) -> Result<Option<Self>, GpuError> {
        let mut sorted = Vec::new();
        let max_bytes = device.limits().max_buffer_size.min(isize::MAX as u64);
        let max = (max_bytes / 12).min(u64::from(u32::MAX) / 3) as usize;
        for (i, inst) in scene.instances.iter().enumerate() {
            if !inst.visible || inst.material.alpha_mode != AlphaMode::Blend {
                continue;
            }
            let mesh = &inst.mesh;
            if mesh.indices().len() > max - sorted.len() {
                return Err(GpuError::Limit("blend index buffer"));
            }
            // Dotting mesh-space positions with this row avoids three
            // matrix transforms per face. A common eye offset cancels.
            let axis = inst.transform.transpose() * camera.forward().extend(0.);
            sorted.extend(mesh.indices().iter().enumerate().map(|(j, face)| {
                let [p, q, r] = face.map(|k| mesh.positions()[k as usize]);
                Triangle {
                    distance: axis.dot(((p + q + r) / 3.).extend(1.)),
                    instance: i as u32,
                    vertex: 3 * j as u32,
                }
            }));
        }
        if sorted.is_empty() {
            return Ok(None);
        }
        sorted.sort_by(|a, b| b.distance.total_cmp(&a.distance));
        let mut vertices = Vec::with_capacity(sorted.len());
        let mut runs = Vec::new();
        for group in sorted.chunk_by(|a, b| a.instance == b.instance) {
            let first = 3 * vertices.len() as u32;
            vertices.extend(group.iter().map(|t| [t.vertex, t.vertex + 1, t.vertex + 2]));
            runs.push((group[0].instance, first..3 * vertices.len() as u32));
        }
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Sorted transparent faces"),
            usage: wgpu::BufferUsages::INDEX,
            contents: bytemuck::cast_slice(&vertices),
        });
        Ok(Some(Self { indices, runs }))
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, meshes: &MeshCache, scene: &Scene) {
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        for (instance, range) in &self.runs {
            let mesh = &scene.instances[*instance as usize].mesh;
            pass.set_vertex_buffer(0, meshes.buffer(mesh).slice(..));
            pass.draw_indexed(range.clone(), 0, *instance..*instance + 1);
        }
    }
}

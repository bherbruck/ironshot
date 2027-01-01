//! Per-pixel lists of transparent fragments. Scissor tiles bound temporary
//! memory without imposing a fixed layer count on each pixel.
mod tiles;

use super::{
    Attachments, COLOR, DEPTH, IDS, LINEAR,
    meshes::{self, MeshCache},
};
use crate::Scene;
use tiles::Plan;
use wgpu::{Buffer, Device, RenderPipeline, TextureView, util::DeviceExt};

pub(super) use tiles::plan;

pub(super) struct Layers {
    gather: RenderPipeline,
    resolve: RenderPipeline,
    pub base: Attachments,
    links: Buffer,
    fragments: Buffer,
}

fn storage(device: &Device, size: u64, label: &'static str) -> Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn pipeline(device: &Device, module: &wgpu::ShaderModule, gather: bool) -> RenderPipeline {
    let vertices = [Some(meshes::layout())];
    let colors = [COLOR, LINEAR, IDS].map(|format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: if gather {
                wgpu::ColorWrites::empty()
            } else {
                wgpu::ColorWrites::ALL
            },
        })
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(if gather {
            "Collect transparent fragments"
        } else {
            "Order and composite fragments"
        }),
        layout: None,
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(if gather { "vertex" } else { "fullscreen" }),
            compilation_options: Default::default(),
            buffers: if gather { &vertices } else { &[] },
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(if gather { "gather" } else { "composite" }),
            compilation_options: Default::default(),
            targets: if gather { &colors[..1] } else { &colors },
        }),
        primitive: Default::default(),
        depth_stencil: (!gather).then_some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_compare: Some(wgpu::CompareFunction::Always),
            depth_write_enabled: Some(true),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

pub(super) struct Pass<'a> {
    pub device: &'a Device,
    pub scene: &'a Scene,
    pub meshes: &'a MeshCache,
    pub buffers: &'a [Buffer; 4],
    pub output: &'a Attachments,
    pub target: &'a TextureView,
}

impl Layers {
    pub fn prepare<'a>(
        cache: &'a mut Option<Self>,
        device: &Device,
        module: &wgpu::ShaderModule,
        plan: &Plan,
    ) -> &'a Self {
        let result = cache.get_or_insert_with(|| Self {
            gather: pipeline(device, module, true),
            resolve: pipeline(device, module, false),
            base: Attachments::new(device, plan.size),
            links: storage(device, plan.links, "Fragment heads"),
            fragments: storage(device, plan.fragments, "Transparent fragments"),
        });
        if result.base.depth.size() != plan.size {
            result.base = Attachments::new(device, plan.size);
        }
        if result.links.size() < plan.links {
            result.links = storage(device, plan.links, "Fragment heads");
        }
        if result.fragments.size() < plan.fragments {
            result.fragments = storage(device, plan.fragments, "Transparent fragments");
        }
        result
    }

    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, pass: Pass<'_>, plan: &Plan) {
        let Pass {
            device,
            scene,
            meshes,
            buffers,
            output,
            target,
        } = pass;
        let [base, depth, keys, linear, ids, nearest] = [
            &self.base.linear,
            &self.base.depth,
            &self.base.ids,
            &output.linear,
            &output.ids,
            &output.depth,
        ]
        .map(|t| t.create_view(&Default::default()));
        let colors = [target, &linear, &ids].map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })
        });
        for &[x, y, w, h] in &plan.tiles {
            encoder.clear_buffer(&self.links, 0, Some(4 * (1 + u64::from(w) * u64::from(h))));
            let tile = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Transparency tile"),
                contents: bytemuck::bytes_of(&[x, y, w, h]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            fn buffer(binding: u32, buf: &Buffer) -> wgpu::BindGroupEntry<'_> {
                wgpu::BindGroupEntry {
                    binding,
                    resource: buf.as_entire_binding(),
                }
            }
            fn view(binding: u32, tex: &TextureView) -> wgpu::BindGroupEntry<'_> {
                wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(tex),
                }
            }
            let inputs = |pipeline: &RenderPipeline, entries: &[wgpu::BindGroupEntry<'_>]| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Fragment list inputs"),
                    layout: &pipeline.get_bind_group_layout(0),
                    entries,
                })
            };
            let gather = inputs(
                &self.gather,
                &[
                    buffer(0, &buffers[0]),
                    buffer(1, &buffers[1]),
                    buffer(2, &buffers[2]),
                    buffer(3, &buffers[3]),
                    view(5, &depth),
                    buffer(7, &self.links),
                    buffer(8, &self.fragments),
                    buffer(9, &tile),
                ],
            );
            {
                let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Gather transparent fragments"),
                    color_attachments: &colors[..1],
                    ..Default::default()
                });
                render.set_scissor_rect(x, y, w, h);
                render.set_pipeline(&self.gather);
                render.set_bind_group(0, &gather, &[]);
                meshes.draw(&mut render, scene, true);
            }
            let resolve = inputs(
                &self.resolve,
                &[
                    buffer(0, &buffers[0]),
                    buffer(1, &buffers[1]),
                    view(4, &base),
                    view(5, &depth),
                    view(6, &keys),
                    buffer(7, &self.links),
                    buffer(8, &self.fragments),
                    buffer(9, &tile),
                ],
            );
            let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Resolve transparent fragments"),
                color_attachments: &colors,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &nearest,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            render.set_scissor_rect(x, y, w, h);
            render.set_pipeline(&self.resolve);
            render.set_bind_group(0, &resolve, &[]);
            render.draw(0..3, 0..1);
        }
    }
}

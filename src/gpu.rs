//! GPU previews for native applications and browsers.
//!
//! Share the host's device via [GpuRenderer::from_device_async], record a pass
//! with [GpuRenderer::encode], then submit the encoder through the same queue.
//! Native hosts can also render headless into a CPU-readable [crate::Frame].
//!
//! The preview applies base color, metallic-roughness, emission, transmission,
//! tangent-space normal and both iridescence maps in [crate::texture::TextureSet].
//! Transmission approximates a pane against the backdrop. Use the path
//! tracer for refracted geometry and absorption.
//! Visible maps and UV streams must fit one storage buffer binding. Count
//! four bytes per texel of each distinct image, sampler descriptors, and
//! eight bytes per textured triangle corner (24 with authored tangents).
//! Instances share data across frames, including animated poses.
//!
//! [crate::shading::AlphaMode] controls base-color coverage. The preview
//! orders transparent fragments per pixel, composites them in linear
//! light and picks the nearest surface with positive coverage.
mod atlas;
mod blend;
mod light;
#[cfg(not(target_arch = "wasm32"))]
pub mod mattes;
mod meshes;
mod pipeline;
mod preview;
#[cfg(not(target_arch = "wasm32"))]
mod readback;
pub mod trace;

use crate::{Camera, RenderError, Scene, renderer::validate};
#[cfg(not(target_arch = "wasm32"))]
use crate::{Frame, Renderer};
#[cfg(not(target_arch = "wasm32"))]
use readback::Readback;
use thiserror::Error;
pub use wgpu;
use wgpu::{Device, Queue, Texture, TextureFormat, TextureUsages};

/// A single-sample 2D attachment in this format is accepted by [GpuRenderer::encode].
pub const COLOR: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const LINEAR: TextureFormat = TextureFormat::Rgba16Float;
const IDS: TextureFormat = TextureFormat::Rg32Uint;
const DEPTH: TextureFormat = TextureFormat::Depth32Float;

// A negative threshold means continuous coverage. An opaque material
// always passes the mask test, including at zero texture alpha.
fn coverage(material: crate::Material) -> [f32; 2] {
    use crate::shading::AlphaMode;
    match material.alpha_mode {
        AlphaMode::Opaque => [1., 0.],
        AlphaMode::Mask { cutoff } => [material.opacity, cutoff],
        AlphaMode::Blend => [material.opacity, -1.],
    }
}

#[derive(Debug, Error)]
pub enum GpuError {
    #[error("no suitable graphics adapter: {0}")]
    Adapter(#[from] wgpu::RequestAdapterError),
    #[error("device creation failed: {0}")]
    Device(#[from] wgpu::RequestDeviceError),
    #[error("GPU validation failed: {0}")]
    Validation(String),
    #[error("GPU limit: {0}")]
    Limit(&'static str),
    #[cfg(not(target_arch = "wasm32"))]
    #[error("GPU readback failed: {0}")]
    Readback(String),
    #[error(
        "expected a single-sample RGBA8 sRGB 2D render attachment with one layer and one mip level"
    )]
    Target,
}

impl From<GpuError> for RenderError {
    fn from(value: GpuError) -> Self {
        Self::Backend(Box::new(value))
    }
}

/// One renderer per viewport. Cached meshes are shared across frame submissions.
pub struct GpuRenderer {
    /// Clear the viewport to transparent black. Outputs use straight alpha.
    pub transparent: bool,
    device: Device,
    queue: Queue,
    adapter_name: Option<String>,
    pipeline: wgpu::RenderPipeline,
    masked: std::sync::OnceLock<wgpu::RenderPipeline>,
    module: wgpu::ShaderModule,
    layers: Option<blend::Layers>,
    meshes: meshes::MeshCache,
    textures: Option<preview::Textures>,
    attachments: Option<Attachments>,
    #[cfg(not(target_arch = "wasm32"))]
    export: Option<(Texture, Readback)>,
}

struct Attachments {
    linear: Texture,
    ids: Texture,
    depth: Texture,
}

fn texture(device: &Device, size: wgpu::Extent3d, format: TextureFormat) -> Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Ironshot attachment"),
        size,
        format,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        usage: TextureUsages::RENDER_ATTACHMENT
            | TextureUsages::COPY_SRC
            | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

impl GpuRenderer {
    /// Create a native high-performance adapter without opening a window.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn headless() -> Result<Self, GpuError> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let info = adapter.get_info();
        let mut desc = wgpu::DeviceDescriptor::default();
        desc.required_limits.max_buffer_size = adapter.limits().max_buffer_size;
        desc.required_limits.max_storage_buffer_binding_size =
            adapter.limits().max_storage_buffer_binding_size;
        let (device, queue) = pollster::block_on(adapter.request_device(&desc))?;
        let mut renderer = Self::from_device(device, queue)?;
        renderer.adapter_name = Some(format!("{} ({:?})", info.name, info.backend));
        Ok(renderer)
    }

    /// Blocking native counterpart of [Self::from_device_async].
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_device(device: Device, queue: Queue) -> Result<Self, GpuError> {
        pollster::block_on(Self::from_device_async(device, queue))
    }

    /// Share an existing device and its matching queue. Cloned wgpu handles
    /// preserve the original GPU context. Pipeline validation is awaited so
    /// a browser can resolve its WebGPU error scope on the event loop.
    pub async fn from_device_async(device: Device, queue: Queue) -> Result<Self, GpuError> {
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = pipeline::shader(&device);
        let pipeline = pipeline::create(&device, &module, false);
        let validation = scope.pop().await;
        if let Some(e) = validation.or(internal.pop().await) {
            return Err(GpuError::Validation(e.to_string()));
        }
        Ok(Self {
            device,
            queue,
            adapter_name: None,
            pipeline,
            masked: Default::default(),
            module,
            layers: None,
            transparent: false,
            meshes: Default::default(),
            textures: None,
            attachments: None,
            #[cfg(not(target_arch = "wasm32"))]
            export: None,
        })
    }

    pub fn adapter_name(&self) -> Option<&str> {
        self.adapter_name.as_deref()
    }
    pub fn device(&self) -> &Device {
        &self.device
    }
    pub fn queue(&self) -> &Queue {
        &self.queue
    }
    pub fn cached_meshes(&self) -> usize {
        self.meshes.len()
    }

    /// GPU-side picking keys (instance, face), overwritten by the next render.
    pub fn picking_texture(&self) -> Option<&Texture> {
        self.attachments.as_ref().map(|a| &a.ids)
    }
    pub fn depth_texture(&self) -> Option<&Texture> {
        self.attachments.as_ref().map(|a| &a.depth)
    }
    pub fn linear_texture(&self) -> Option<&Texture> {
        self.attachments.as_ref().map(|a| &a.linear)
    }

    /// Record a preview pass on the host device. Both resources must belong
    /// to this device. The caller submits the encoder. No CPU readback occurs.
    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        camera: &Camera,
        target: &Texture,
    ) -> Result<(), RenderError> {
        validate(scene, camera)?;
        let size = target.size();
        if target.format() != COLOR
            || target.sample_count() != 1
            || target.mip_level_count() != 1
            || size.depth_or_array_layers != 1
            || target.dimension() != wgpu::TextureDimension::D2
            || !target.usage().contains(TextureUsages::RENDER_ATTACHMENT)
        {
            return Err(GpuError::Target.into());
        }
        let device = &self.device;
        self.meshes.prepare(device, scene)?;
        let textures = preview::prepare(&mut self.textures, device, scene)?;
        let plan = blend::plan(device, scene, camera, size)?;
        let layers = plan
            .as_ref()
            .map(|plan| blend::Layers::prepare(&mut self.layers, device, &self.module, plan));
        let masked = scene.instances.iter().any(|i| {
            i.visible
                && matches!(
                    i.material.alpha_mode,
                    crate::shading::AlphaMode::Mask { .. }
                )
        });
        let pipeline = if masked {
            self.masked
                .get_or_init(|| pipeline::create(device, &self.module, true))
        } else {
            &self.pipeline
        };
        let (bindings, buffers) = pipeline::snapshot(
            device,
            pipeline,
            textures,
            scene,
            camera,
            size.width as f32 / size.height as f32,
        )?;
        let a = self
            .attachments
            .get_or_insert_with(|| Attachments::new(device, size));
        if a.depth.size() != size {
            *a = Attachments::new(device, size)
        }
        let base = layers.map_or(&*a, |l| &l.base);
        let [color, linear, ids, depth] = [target, &base.linear, &base.ids, &base.depth]
            .map(|tex| tex.create_view(&Default::default()));
        let light = &scene.lighting;
        let bg = light.background;
        let mapped = light.tone_map.apply(bg * light.exposure.exp2());
        let clear = |c: glam::Vec3| {
            if self.transparent {
                wgpu::Color::TRANSPARENT
            } else {
                wgpu::Color {
                    r: c.x as f64,
                    g: c.y as f64,
                    b: c.z as f64,
                    a: 1.,
                }
            }
        };
        let colors = [
            (&color, clear(mapped)),
            (&linear, clear(bg)),
            (&ids, wgpu::Color::TRANSPARENT),
        ]
        .map(|(view, value)| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(value),
                    store: wgpu::StoreOp::Store,
                },
            })
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Ironshot preview"),
            color_attachments: &colors,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bindings, &[]);
        self.meshes.draw(&mut pass, scene, false);
        drop(pass);
        if let (Some(layers), Some(plan)) = (layers, plan.as_ref()) {
            layers.encode(
                encoder,
                blend::Pass {
                    device,
                    scene,
                    meshes: &self.meshes,
                    buffers: &buffers,
                    output: a,
                    target: &color,
                },
                plan,
            );
        }
        Ok(())
    }
}

impl Attachments {
    fn new(device: &Device, size: wgpu::Extent3d) -> Self {
        Self {
            linear: texture(device, size, LINEAR),
            ids: texture(device, size, IDS),
            depth: texture(device, size, DEPTH),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Renderer for GpuRenderer {
    fn render_frame(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        frame: &mut Frame,
    ) -> Result<(), RenderError> {
        let size = wgpu::Extent3d {
            width: frame.width(),
            height: frame.height(),
            depth_or_array_layers: 1,
        };
        if self
            .export
            .as_ref()
            .is_none_or(|(color, _)| color.size() != size)
        {
            if size.width.max(size.height) > self.device.limits().max_texture_dimension_2d {
                return Err(GpuError::Limit("maximum texture dimension").into());
            }
            let readback = Readback::new(&self.device, size.width, size.height)?;
            self.export = Some((texture(&self.device, size, COLOR), readback));
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let color = self.export.as_ref().unwrap().0.clone();
        self.encode(&mut encoder, scene, camera, &color)?;
        let a = self.attachments.as_ref().unwrap();
        let readback = &self.export.as_ref().unwrap().1;
        readback.copy(&mut encoder, &color, &a.linear, &a.ids, &a.depth);
        self.queue.submit([encoder.finish()]);
        readback.read(&self.device, frame)?;
        Ok(())
    }
}

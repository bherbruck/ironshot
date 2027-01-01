//! Present Ironshot's sRGB attachment directly to a WebGPU canvas.
//! A frame uses one command buffer and never maps GPU memory on the CPU.

use crate::{
    Camera, Scene,
    gpu::{COLOR, GpuRenderer, trace::GpuPathTracer},
};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use web_sys::HtmlCanvasElement;
use wgpu::{CurrentSurfaceTexture, TextureFormat, TextureUsages};

pub(super) struct SurfaceRenderer {
    renderer: GpuRenderer,
    tracer: Result<GpuPathTracer, String>,
    tracing: Arc<AtomicBool>,
    refresh_pending: bool,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    blit: wgpu::RenderPipeline,
    target: Option<Target>,
    lost: Arc<OnceLock<String>>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pass {
    Preview,
    // Raster exports cannot skip a pose if the canvas is unavailable.
    Capture,
    Refine,
    Snapshot,
}

impl SurfaceRenderer {
    pub(super) async fn new(canvas: HtmlCanvasElement) -> Result<Self, String> {
        // Acquire the device first. If WebGPU is unavailable the canvas
        // remains unclaimed and a host can still request a 2D context.
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("WebGPU adapter unavailable: {e}"))?;
        // Default WebGPU limits can reject a path-tracing buffer that the
        // adapter can actually hold. Request capacity without allocating it.
        let limits = adapter.limits();
        let mut descriptor = wgpu::DeviceDescriptor::default();
        descriptor.required_limits.max_buffer_size = limits.max_buffer_size.min(512 << 20);
        descriptor.required_limits.max_storage_buffer_binding_size =
            limits.max_storage_buffer_binding_size.min(512 << 20);
        let (device, queue) = adapter
            .request_device(&descriptor)
            .await
            .map_err(|e| format!("Cannot request a WebGPU device: {e}"))?;
        let lost = Arc::new(OnceLock::new());
        let signal = Arc::clone(&lost);
        device.set_device_lost_callback(move |reason, message| {
            let _ = signal.set(format!("WebGPU device lost ({reason:?}): {message}"));
        });
        let renderer = GpuRenderer::from_device_async(device, queue)
            .await
            .map_err(|e| e.to_string())?;
        // A failed compute pipeline should not disable hardware rasterization.
        let tracer = GpuPathTracer::from_device_async(
            renderer.device().clone(),
            renderer.queue().clone(),
            1,
            2,
        )
        .await
        .map_err(|e| e.to_string());
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|e| format!("Cannot open WebGPU canvas: {e}"))?;
        // WebGPU prefers either RGBA8 or BGRA8 unorm. The first draw
        // configures the actual backing size, in physical pixels.
        let mut config = surface
            .get_default_config(&adapter, 1, 1)
            .ok_or("No WebGPU canvas format available")?;
        // WebGPU canvases consume premultiplied RGBA. The render target
        // remains straight alpha until the presentation pass below.
        config.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
        let device = renderer.device();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let blit = blit_pipeline(device, config.format);
        if let Some(error) = scope.pop().await {
            return Err(format!("Cannot create canvas pipeline: {error}"));
        }
        Ok(Self {
            renderer,
            tracer,
            tracing: Arc::new(AtomicBool::new(false)),
            refresh_pending: false,
            surface,
            config,
            blit,
            target: None,
            lost,
        })
    }

    pub(super) fn trace_error(&self) -> Option<String> {
        self.tracer.as_ref().err().cloned()
    }

    pub(super) fn light_export(
        &self,
        scene: &Scene,
        camera: &Camera,
        size: [u32; 2],
        samples: u32,
        transparent: bool,
    ) -> Result<crate::gpu::trace::LightExport, String> {
        if let Some(error) = self.lost.get() {
            return Err(error.clone());
        }
        self.tracer
            .as_ref()
            .map_err(Clone::clone)?
            .light_export(scene, camera, size, samples, transparent)
            .map_err(|e| e.to_string())
    }

    pub(super) fn transparent(&mut self, enabled: bool) {
        self.renderer.transparent = enabled;
        if let Ok(tracer) = &mut self.tracer
            && tracer.transparent != enabled
        {
            tracer.transparent = enabled;
            tracer.reset();
        }
    }

    pub(super) fn set_denoise(&mut self, enabled: bool) -> Result<(), String> {
        let tracer = self.tracer.as_mut().map_err(|e| e.clone())?;
        // A completed trace may have no more refinement frames scheduled.
        // Its next snapshot must resolve the same samples with the new filter.
        if tracer.denoise() != enabled {
            tracer.set_denoise(enabled);
            self.refresh_pending = tracer.accumulated_samples() > 0;
        }
        Ok(())
    }

    pub(super) fn guiding(&mut self, paths: u32) -> Result<(), String> {
        if paths > 65_536 {
            return Err("Choose up to 65,536 training paths".into());
        }
        let tracer = self.tracer.as_mut().map_err(|e| e.clone())?;
        tracer.guiding = (paths > 0).then_some(crate::trace::Guiding {
            paths,
            ..Default::default()
        });
        Ok(())
    }

    pub(super) fn guiding_cells(&self) -> usize {
        self.tracer.as_ref().map_or(0, GpuPathTracer::guiding_cells)
    }

    pub(super) fn caustics(&mut self, photons: u32, radius: f32) -> Result<(), String> {
        if photons > 1_048_576 {
            return Err("Choose up to 1,048,576 photons for WebGPU.".into());
        }
        if radius < 0. || (radius != 0. && (photons == 0 || !(radius * radius).is_normal())) {
            return Err("Choose a positive caustic radius in scene units or zero for auto.".into());
        }
        let tracer = self.tracer.as_mut().map_err(|e| e.clone())?;
        let options = (photons > 0).then_some(crate::trace::Caustics {
            photons,
            radius,
            ..Default::default()
        });
        if tracer.caustics != options {
            tracer.caustics = options;
            tracer.reset();
        }
        Ok(())
    }

    pub(super) fn caustic_launches(&self) -> u32 {
        self.tracer
            .as_ref()
            .map_or(0, GpuPathTracer::caustic_launches)
    }

    pub(super) fn caustic_radius(&self) -> Option<f32> {
        self.tracer.as_ref().ok()?.caustic_radius()
    }

    pub(super) fn bounces(&mut self, depth: u32) -> Result<(), String> {
        if depth > 32 {
            return Err("Maximum path depth is 32 bounces".into());
        }
        let tracer = self.tracer.as_mut().map_err(|e| e.clone())?;
        tracer.bounces = depth;
        tracer.reset();
        Ok(())
    }

    pub(super) fn draw(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        width: u32,
        height: u32,
        pass: Pass,
    ) -> Result<u32, String> {
        if let Some(error) = self.lost.get() {
            return Err(error.clone());
        }
        if pass == Pass::Refine && self.tracing.load(Ordering::Acquire) {
            return Ok(self.tracer.as_ref().map_or(0, |t| t.accumulated_samples()));
        }
        let device = self.renderer.device();
        if width == 0 || height == 0 || width.max(height) > device.limits().max_texture_dimension_2d
        {
            return Err(format!("Unsupported canvas size {width}×{height}"));
        }
        if self.target.is_none() || self.config.width != width || self.config.height != height {
            if pass == Pass::Snapshot {
                return Err("The viewport has changed. Wait for the next frame.".into());
            }
            self.config.width = width;
            self.config.height = height;
            // wgpu also updates the canvas width and height attributes.
            self.surface.configure(device, &self.config);
            self.target = Some(Target::new(device, &self.blit, &self.config));
        }
        let mut current = self.surface.get_current_texture();
        if matches!(current, CurrentSurfaceTexture::Outdated) {
            self.surface.configure(device, &self.config);
            current = self.surface.get_current_texture();
        }
        let (output, resize) = match current {
            CurrentSurfaceTexture::Success(output) => (output, false),
            CurrentSurfaceTexture::Suboptimal(output) => (output, true),
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded
                if matches!(pass, Pass::Preview | Pass::Refine) =>
            {
                return Ok(self.tracer.as_ref().map_or(0, |t| t.accumulated_samples()));
            }
            error => return Err(format!("Cannot acquire WebGPU canvas frame: {error:?}")),
        };
        let target = self.target.as_ref().expect("configured canvas");
        let mut encoder = device.create_command_encoder(&Default::default());
        let samples = match pass {
            Pass::Preview | Pass::Capture => {
                if let Ok(tracer) = &mut self.tracer {
                    tracer.reset();
                }
                self.renderer
                    .encode(&mut encoder, scene, camera, &target.color)
                    .map_err(|e| e.to_string())?;
                0
            }
            Pass::Refine => {
                let tracer = self.tracer.as_mut().map_err(|e| e.clone())?;
                tracer
                    .encode(&mut encoder, scene, camera, &target.color)
                    .map_err(|e| e.to_string())?;
                tracer.accumulated_samples()
            }
            Pass::Snapshot => {
                // Queue the resolve behind any in-flight refinement. The
                // following blit and canvas readback see the same image.
                if self.refresh_pending
                    && let Ok(tracer) = &mut self.tracer
                    && tracer.accumulated_samples() > 0
                {
                    tracer
                        .refresh(&mut encoder, scene, &target.color)
                        .map_err(|e| e.to_string())?;
                }
                self.tracer.as_ref().map_or(0, |t| t.accumulated_samples())
            }
        };
        let view = output.texture.create_view(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Ironshot canvas presentation"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.blit);
            pass.set_bind_group(0, &target.binding, &[]);
            pass.draw(0..3, 0..1);
        }
        let queue = self.renderer.queue();
        queue.submit([encoder.finish()]);
        self.refresh_pending = false;
        if pass == Pass::Refine {
            // Never build a queue of stale rays behind an interactive drag.
            let tracing = Arc::clone(&self.tracing);
            tracing.store(true, Ordering::Release);
            queue.on_submitted_work_done(move || tracing.store(false, Ordering::Release));
        }
        queue.present(output);
        if resize {
            self.target = None;
        }
        Ok(samples)
    }
}

struct Target {
    color: wgpu::Texture,
    binding: wgpu::BindGroup,
}

impl Target {
    fn new(
        device: &wgpu::Device,
        pipeline: &wgpu::RenderPipeline,
        config: &wgpu::SurfaceConfiguration,
    ) -> Self {
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Ironshot viewport"),
            size: wgpu::Extent3d {
                width: config.width,
                height: config.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[TextureFormat::Rgba8Unorm],
        });
        // The preview pass already encoded linear light to sRGB. On a
        // non-sRGB canvas read the encoded bytes through a plain UNORM
        // view, avoiding a second transfer function and preserving dark
        // shades. An sRGB target would instead require a decoded sample.
        let view = color.create_view(&wgpu::TextureViewDescriptor {
            format: Some(if config.format.is_srgb() {
                COLOR
            } else {
                TextureFormat::Rgba8Unorm
            }),
            ..Default::default()
        });
        let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Ironshot viewport source"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        Self { color, binding }
    }
}

// One covering triangle. Fragment positions and textureLoad both use
// top-left pixel coordinates, so there is no UV flip or resampling.
const BLIT: &str = r#"
@group(0) @binding(0) var source_image: texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4f(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fragment(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let color = textureLoad(source_image, vec2i(pos.xy), 0);
    return vec4f(color.rgb * color.a, color.a);
}
"#;

fn blit_pipeline(device: &wgpu::Device, format: TextureFormat) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Ironshot canvas blit"),
        source: wgpu::ShaderSource::Wgsl(BLIT.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Ironshot canvas blit"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fragment"),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

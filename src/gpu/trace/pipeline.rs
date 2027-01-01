use super::{Image, Settings, World};
use crate::{
    Projection, Scene, ToneMap,
    gpu::{COLOR, DEPTH, IDS, LINEAR},
};
use bytemuck::{Pod, Zeroable};
use std::sync::OnceLock;
use wgpu::{
    Buffer, Device, Texture,
    util::{BufferInitDescriptor, DeviceExt},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Globals {
    vp: [f32; 16],
    eye: [f32; 4],
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    ambient: [f32; 4],
    studio: [f32; 4],
    background: [f32; 4],
    counts: [u32; 4],
    pub image: [u32; 4],
    panorama: [f32; 4],
    pub sampling: [u32; 4],
}

impl Globals {
    pub fn upload(&self, device: &Device) -> Buffer {
        device.create_buffer_init(&BufferInitDescriptor {
            label: Some("Path settings"),
            contents: bytemuck::bytes_of(self),
            usage: wgpu::BufferUsages::UNIFORM,
        })
    }

    pub fn new(scene: &Scene, settings: Settings, world: &World, image: &Image) -> Self {
        let camera = settings.camera;
        let size = image.attachments.depth.size();
        let aspect = size.width as f32 / size.height as f32;
        let light = &scene.lighting;
        let forward = camera.forward();
        let right = forward.cross(camera.up).normalize();
        let up = right.cross(forward);
        let (scale, focus) = match camera.projection {
            Projection::Perspective { fov_y } => (
                (fov_y * 0.5).tan(),
                camera
                    .focus_distance
                    .unwrap_or_else(|| camera.eye.distance(camera.target)),
            ),
            Projection::Orthographic { height } => (height * 0.5, 0.),
        };
        let profile = match light.tone_map {
            ToneMap::AgX => 0.,
            ToneMap::AgXOcio => 1.,
            ToneMap::Clip => 2.,
        };
        Self {
            vp: camera.view_projection(aspect).to_cols_array(),
            eye: camera.eye.extend(focus).into(),
            forward: forward.extend(camera.lens_radius).into(),
            right: (right * (aspect * scale)).extend(camera.near).into(),
            up: (up * scale).extend(camera.far).into(),
            ambient: light.ambient.extend(light.exposure.exp2()).into(),
            studio: [
                light.studio.map_or(0., |s| s.intensity),
                light.studio.map_or(0., |s| s.rotation),
                profile,
                settings.glossy_filter,
            ],
            background: light
                .background
                .extend(f32::from(!settings.transparent))
                .into(),
            counts: [
                (light.lights.len() + light.punctual.len() + light.areas.len()) as u32,
                world.node_count,
                settings.bounces,
                settings.seed,
            ],
            image: [size.width, size.height, 0, 0],
            panorama: light.hdri.as_ref().map_or([0.; 4], |d| {
                let (w, h) = d.dimensions();
                [w as f32, h as f32, d.rotation(), d.strength()]
            }),
            sampling: [
                // Low bit indicates dome sampling, upper bits count mesh cells.
                (world.emitters.count << 1) | u32::from(world.distribution.enabled),
                0, // band origin, set per dispatch
                (1.0 / size.width as f32).to_bits(),
                (1.0 / size.height as f32).to_bits(),
            ],
        }
    }
}

// Lazy shader permutations. Keep the ordinary opaque variant free of
// interior camera probes, wavelength replays and alpha decisions.
const SPECTRAL: usize = 1;
const CUTOUTS: usize = 2;
const SCATTERING: usize = 4;
const FIBERS: usize = 8;
const OPENPBR: usize = 16;
const IRIDESCENCE: usize = 32;
const GUIDING: usize = 64;
const ADAPTIVE_CARDS: usize = 128;
const CAUSTICS: usize = 256;
// The high digits select no grids, two slots, or eight slots.
const GRIDS: usize = 512;
const VARIANTS: usize = 3 * GRIDS;

// Keep the lazy caches off the stack, including during browser clones.
type PipelineCache = Box<[OnceLock<wgpu::ComputePipeline>]>;

fn pipeline_cache() -> PipelineCache {
    (0..VARIANTS).map(|_| OnceLock::new()).collect()
}

fn variant(world: &World) -> usize {
    usize::from(world.dispersive) * SPECTRAL
        + usize::from(world.alpha) * CUTOUTS
        + usize::from(world.scattering) * SCATTERING
        + usize::from(!world.bindings.fibers.is_empty()) * FIBERS
        + usize::from(!world.bindings.openpbr.is_empty()) * OPENPBR
        + usize::from(world.iridescent) * IRIDESCENCE
        + usize::from(world.guide.is_some()) * GUIDING
        + usize::from(world.adaptive_cards) * ADAPTIVE_CARDS
        + usize::from(world.caustics.is_some()) * CAUSTICS
        + match world.volumes.len() {
            0 => 0,
            1 | 2 => GRIDS,
            _ => 2 * GRIDS,
        }
}

#[derive(Clone, Copy, PartialEq)]
enum Kernel {
    Beauty,
    Capture,
    Photons,
}

#[cfg_attr(all(target_arch = "wasm32", feature = "browser"), derive(Clone))]
pub(super) struct Pipelines {
    pub ray_query: bool,
    module: wgpu::ShaderModule,
    integrate: PipelineCache,
    photons: PipelineCache,
    #[cfg(any(not(target_arch = "wasm32"), feature = "browser"))]
    capture: PipelineCache,
    resolve: wgpu::RenderPipeline,
    denoise: OnceLock<wgpu::RenderPipeline>,
    pub(super) sobol: wgpu::TextureView,
}

impl Pipelines {
    fn compute(
        device: &Device,
        module: &wgpu::ShaderModule,
        index: usize,
        kernel: Kernel,
    ) -> wgpu::ComputePipeline {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(if kernel == Kernel::Photons {
                "Trace focused photons"
            } else if index & SPECTRAL != 0 {
                "Trace spectral paths"
            } else {
                "Trace RGB paths"
            }),
            layout: None,
            module,
            entry_point: Some(if kernel == Kernel::Photons {
                "emit_photons"
            } else {
                "integrate"
            }),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[
                    ("DISPERSION", f64::from(index & SPECTRAL != 0)),
                    ("ALPHA", f64::from(index & CUTOUTS != 0)),
                    ("SCATTERING", f64::from(index & SCATTERING != 0)),
                    ("ADAPTIVE_CARDS", f64::from(index & ADAPTIVE_CARDS != 0)),
                ],
                ..Default::default()
            },
            cache: None,
        })
    }

    fn source(ray_query: bool, index: usize, kernel: Kernel) -> String {
        let capture = kernel == Kernel::Capture;
        let traversal = match ray_query {
            #[cfg(not(target_arch = "wasm32"))]
            true => include_str!("query.wgsl"),
            _ => include_str!("bvh.wgsl"),
        };
        let mut source = [
            traversal,
            concat!(
                include_str!("geometry.wgsl"),
                "\n",
                include_str!("../lighting.wgsl"),
                "\n",
                include_str!("atlas.wgsl"),
                "\n",
                include_str!("../sampler.wgsl"),
                "\n",
                include_str!("scatter.wgsl"),
                "\n",
                include_str!("alpha.wgsl"),
                "\n",
                include_str!("dispersion.wgsl"),
                "\n",
                include_str!("bsdf.wgsl"),
                "\n",
                include_str!("glass.wgsl"),
                "\n",
                include_str!("cards.wgsl"),
                "\n",
                include_str!("importance.wgsl"),
                "\n",
                include_str!("emitters.wgsl"),
                "\n",
                include_str!("integrate.wgsl")
            ),
        ]
        .concat();
        if kernel == Kernel::Photons {
            source.push_str(concat!(
                "\n",
                include_str!("photon_grid.wgsl"),
                "\n",
                include_str!("deposit.wgsl"),
                "\n",
                include_str!("photons.wgsl")
            ));
        } else if index & CAUSTICS != 0 {
            source.push_str(concat!(
                "\n",
                include_str!("photon_grid.wgsl"),
                "\n",
                include_str!("lookup.wgsl"),
                "\n",
                include_str!("gather.wgsl")
            ));
            source = source.replace("// @caustics ", "");
        }
        // Both resolves use the shared base module, regardless of which
        // specialized compute shader wrote the image.
        if index == 0 && kernel == Kernel::Beauty {
            source.push('\n');
            source.push_str(include_str!("denoise.wgsl"));
        }
        // Fibre state includes four distributions per invocation. Keep
        // it out of the ordinary shader, including its private storage.
        if index & FIBERS != 0 {
            source = source.replace("// @fiber ", "");
            source.push('\n');
            source.push_str(include_str!("fiber.wgsl"));
        }
        if index & OPENPBR != 0 {
            source = source.replace("// @openpbr ", "");
            source.push_str(concat!(
                "\n",
                include_str!("openpbr.wgsl"),
                "\n",
                include_str!("layers.wgsl")
            ));
        }
        if index & IRIDESCENCE != 0 {
            source = source.replace("// @film ", "");
            source.push('\n');
            source.push_str(include_str!("iridescence.wgsl"));
        }
        if index >= GRIDS {
            source = source
                .replace("// @grid ", "")
                .replace("const GRID_ENABLED=false;", "const GRID_ENABLED=true;");
            // Keep the common single and dual-grid cases small.
            source.push_str(if index >= 2 * GRIDS {
                "\nconst GRID_CAPACITY=8u;\n"
            } else {
                "\nconst GRID_CAPACITY=2u;\n"
            });
            source.push_str(include_str!("volume.wgsl"));
        }
        // Expand these last so that optional modules can also call the
        // recorder and use the same guide as the ordinary beauty pass.
        if capture {
            source.push('\n');
            source.push_str(include_str!("capture.wgsl"));
        }
        if index & GUIDING != 0 {
            source.push('\n');
            source.push_str(include_str!("guiding.wgsl"));
            source = source.replace("// @guiding ", "");
        }
        if capture {
            source = source.replace("// @capture ", "");
        }
        source
    }

    pub(super) fn photon_pass(&self, device: &Device, world: &World) -> &wgpu::ComputePipeline {
        // Omit camera-only features and pack the four remaining flags.
        let flags = variant(world);
        let grids = flags / GRIDS;
        let base = flags & (SPECTRAL | CUTOUTS | SCATTERING);
        let film = flags & IRIDESCENCE;
        let index = base | film | (grids * GRIDS);
        let slot = 16 * grids + 8 * usize::from(film != 0) + base;
        self.photons[slot].get_or_init(|| {
            let kernel = Kernel::Photons;
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Caustic photon transport"),
                source: wgpu::ShaderSource::Wgsl(
                    Self::source(self.ray_query, index, kernel).into(),
                ),
            });
            Self::compute(device, &module, index, kernel)
        })
    }

    // A separate module keeps ordinary beauty shaders
    // entirely free of capture storage, private arrays and recorder calls.
    #[cfg(any(not(target_arch = "wasm32"), feature = "browser"))]
    pub async fn lighting(
        &self,
        device: &Device,
        world: &World,
    ) -> Result<&wgpu::ComputePipeline, super::GpuError> {
        let index = variant(world);
        let slot = &self.capture[index];
        if let Some(pipeline) = slot.get() {
            return Ok(pipeline);
        }
        let source = Self::source(self.ray_query, index, Kernel::Capture);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Ironshot lighting passes"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = Self::compute(device, &module, index, Kernel::Capture);
        // Pop both scopes before yielding. An interactive host may start
        // another export on the same device while compilation is pending.
        let validation = scope.pop();
        let internal = internal.pop();
        if let Some(error) = validation.await.or(internal.await) {
            return Err(super::GpuError::Validation(error.to_string()));
        }
        Ok(slot.get_or_init(|| pipeline))
    }

    fn resolver(device: &Device, module: &wgpu::ShaderModule, entry: &str) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(entry),
            layout: None,
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[COLOR, LINEAR, IDS].map(|format| {
                    Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })
                }),
            }),
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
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

    pub fn new(device: &Device, queue: &wgpu::Queue, ray_query: bool) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Ironshot path tracing"),
            source: wgpu::ShaderSource::Wgsl(Self::source(ray_query, 0, Kernel::Beauty).into()),
        });
        let mut integrate = pipeline_cache();
        integrate[0] = OnceLock::from(Self::compute(device, &module, 0, Kernel::Beauty));
        let resolve = Self::resolver(device, &module, "resolve");
        // Share the CPU tracer's digital net. An integer texture keeps the
        // compute shader within WebGPU's eight portable storage bindings.
        let net = &crate::trace::NET;
        let sobol = device
            .create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some("Sobol directions"),
                    size: wgpu::Extent3d {
                        width: net[0].len() as u32,
                        height: net.len() as u32,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R16Uint,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                bytemuck::cast_slice(net.as_flattened()),
            )
            .create_view(&Default::default());
        Self {
            ray_query,
            module,
            integrate,
            photons: (0..48).map(|_| OnceLock::new()).collect(),
            #[cfg(any(not(target_arch = "wasm32"), feature = "browser"))]
            capture: pipeline_cache(),
            resolve,
            denoise: OnceLock::new(),
            sobol,
        }
    }

    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, pass: Pass<'_>, denoise: bool) {
        let Pass {
            device,
            scene,
            settings,
            world,
            image,
            target,
            submit,
            first,
            count,
        } = pass;
        let mut globals = Globals::new(scene, settings, world, image);
        let index = variant(world);
        let integrate = self.integrate[index].get_or_init(|| {
            if index & (FIBERS | OPENPBR | IRIDESCENCE | GUIDING | CAUSTICS) == 0 && index < GRIDS {
                return Self::compute(device, &self.module, index, Kernel::Beauty);
            }
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Ironshot specialized paths"),
                source: wgpu::ShaderSource::Wgsl(
                    Self::source(self.ray_query, index, Kernel::Beauty).into(),
                ),
            });
            Self::compute(device, &module, index, Kernel::Beauty)
        });
        let paths_per_pixel = if world.dispersive { 3 } else { 1 };
        let [width, height, _, _] = globals.image;
        let end = first + count;
        // Keep a pixel's sample sequence in one invocation for typical final
        // frames. Limit dispatch work by row bands instead of repeatedly
        // resolving the same pixels. Start on whole 8-row workgroups.
        let (chunk, budget) = if world.volumes.is_empty() && world.caustics.is_none() {
            (128, 8_388_608)
        } else {
            (16, 524_288)
        };
        for start in (first..end).step_by(chunk as usize) {
            globals.image[2] = start;
            globals.image[3] = (end - start).min(chunk);
            let rows = (budget / paths_per_pixel / globals.image[3] / width / 8).max(1) * 8;
            for y in (0..height).step_by(rows as usize) {
                globals.sampling[1] = y;
                let band = rows.min(height - y);
                let uniform = self.dispatch(encoder, &pass, integrate, &globals, band);
                if end - start <= chunk && y + band == height {
                    self.display(encoder, device, &uniform, image, target, denoise);
                } else if let Some(queue) = submit {
                    // Native export owns its encoder. Submit bounded units so
                    // the OS can schedule other work during expensive shots.
                    // The final readback waits for the ordered queue once.
                    let next = device.create_command_encoder(&Default::default());
                    queue.submit([std::mem::replace(encoder, next).finish()]);
                }
            }
        }
    }

    pub fn dispatch(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pass: &Pass<'_>,
        integrate: &wgpu::ComputePipeline,
        globals: &Globals,
        band: u32,
    ) -> Buffer {
        let Pass {
            device,
            world,
            image,
            ..
        } = *pass;
        let width = globals.image[0];
        let uniform = globals.upload(device);
        let inputs = [
            entry(0, &uniform),
            entry(1, &world.objects),
            entry(2, &world.lights),
            wgpu::BindGroupEntry {
                binding: 3,
                resource: world.acceleration.binding(),
            },
            entry(4, &world.triangles),
            entry(5, &image.sum),
            entry(6, &image.picks),
            entry(9, &world.atlas),
            entry(10, &world.dome),
            texture(11, &world.distribution.view),
            texture(12, &self.sobol),
            texture(13, &world.emitters.view),
        ];
        let mut extended;
        let entries: &[_] = if world.guide.is_some() || world.caustics.is_some() {
            extended = Vec::with_capacity(inputs.len() + 2);
            extended.extend(inputs);
            if let Some(view) = &world.guide {
                extended.push(texture(14, view));
            }
            if let Some(map) = &world.caustics {
                extended.push(texture(15, &map.view));
            }
            &extended
        } else {
            &inputs
        };
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Trace inputs"),
            layout: &integrate.get_bind_group_layout(0),
            entries,
        });
        let mut compute = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Integrate"),
            ..Default::default()
        });
        compute.set_pipeline(integrate);
        compute.set_bind_group(0, &bindings, &[]);
        compute.dispatch_workgroups(width.div_ceil(8), band.div_ceil(8), 1);
        drop(compute);
        uniform
    }

    pub fn display(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &Device,
        uniform: &Buffer,
        image: &Image,
        target: &Texture,
        denoise: bool,
    ) {
        let pipeline = if denoise {
            self.denoise
                .get_or_init(|| Self::resolver(device, &self.module, "denoise"))
        } else {
            &self.resolve
        };
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Trace result"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                entry(0, uniform),
                entry(7, &image.sum),
                entry(8, &image.picks),
            ],
        });
        let a = &image.attachments;
        let [color, linear, ids, depth] =
            [target, &a.linear, &a.ids, &a.depth].map(|t| t.create_view(&Default::default()));
        let colors = [&color, &linear, &ids].map(|view| {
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
            label: Some("Resolve"),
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
        pass.draw(0..3, 0..1);
    }
}

pub(super) fn entry(binding: u32, buffer: &Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

pub(super) fn texture(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

pub(super) struct Pass<'a> {
    pub device: &'a Device,
    pub scene: &'a Scene,
    pub settings: Settings,
    pub world: &'a World,
    pub image: &'a Image,
    pub target: &'a Texture,
    pub submit: Option<&'a wgpu::Queue>,
    pub first: u32,
    pub count: u32,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use wgpu::naga::{
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
    };

    #[test]
    fn camera_variants_validate_and_expose_only_live_bindings() {
        // Exercise both traversals without requiring a ray-query adapter.
        // WGPU infers the bind group layout from resources used by integrate.
        for (query, index, capture) in [
            (false, 0, false),
            (false, GUIDING, false),
            (false, CAUSTICS, false),
            (true, CAUSTICS | CUTOUTS, true),
            (false, GUIDING | OPENPBR | GRIDS, true),
            (true, GUIDING, true),
            (true, VARIANTS - 1, false),
            (false, VARIANTS - 1, true),
            (true, VARIANTS - 1 - GUIDING, true),
        ] {
            let source = Pipelines::source(
                query,
                index,
                if capture {
                    Kernel::Capture
                } else {
                    Kernel::Beauty
                },
            );
            let module = wgsl::parse_str(&source)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            let mut caps = Capabilities::default();
            if query {
                caps |= Capabilities::RAY_QUERY;
            }
            let info = Validator::new(ValidationFlags::all(), caps)
                .validate(&module)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            let integrate = module
                .entry_points
                .iter()
                .position(|e| e.name == "integrate")
                .unwrap();
            let uses = info.get_entry_point(integrate);
            for (slot, flag) in [(14, GUIDING), (15, CAUSTICS)] {
                let binding = module.global_variables.iter().find(|(_, var)| {
                    var.binding
                        .is_some_and(|b| b.group == 0 && b.binding == slot)
                });
                assert_eq!(binding.is_some(), index & flag != 0);
                if let Some((handle, _)) = binding {
                    assert!(!uses[handle].is_empty());
                }
            }
        }
    }

    #[test]
    fn photon_variants_only_need_scene_data_and_launch_buffers() {
        for query in [false, true] {
            for index in [
                0,
                GRIDS | CUTOUTS,
                (2 * GRIDS) | IRIDESCENCE | SPECTRAL | SCATTERING | CUTOUTS,
            ] {
                let source = Pipelines::source(query, index, Kernel::Photons);
                let module = wgsl::parse_str(&source)
                    .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
                let mut caps = Capabilities::default();
                if query {
                    caps |= Capabilities::RAY_QUERY;
                }
                let info = Validator::new(ValidationFlags::all(), caps)
                    .validate(&module)
                    .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
                let pass = module
                    .entry_points
                    .iter()
                    .position(|e| e.name == "emit_photons")
                    .unwrap();
                let uses = info.get_entry_point(pass);
                let mut bindings: Vec<_> = module
                    .global_variables
                    .iter()
                    .filter(|(id, _)| !uses[*id].is_empty())
                    .filter_map(|(_, var)| var.binding.map(|b| b.binding))
                    .collect();
                bindings.sort_unstable();
                assert_eq!(bindings, [0, 1, 2, 3, 4, 9, 12, 15, 16]);
            }
        }
    }
}

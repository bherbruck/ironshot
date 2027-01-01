//! Progressive WebGPU path tracing on native and browser devices.
//!
//! Each pixel owns its path sum and scrambled Sobol sequence. Calling [GpuPathTracer::encode]
//! repeatedly refines a fixed shot. Changing the camera, size, seed, bounce
//! count or scene starts a new image. Submit each recorded pass in order.
//! If a host discards a command encoder, call [GpuPathTracer::reset].
//!
//! The default traversal uses a CPU-built world-space BVH. Capable native
//! hosts can opt into experimental hardware ray queries. Camera-only changes
//! reuse either structure. Glass supports nested closed solids with consistently oriented
//! normals, GGX transmission, absorption and homogeneous volume scattering.
//! Set [crate::Material::abbe] on transmitting glass for wavelength-dependent
//! refraction. Only camera samples that reach this glass replay other bands.
//! [Iridescence](crate::Material::iridescence) on glass, metals and dielectrics
//! uses the same RGB thin-film response and texture channels as the CPU.
//! Rectangular and elliptical lights and RGBE panoramas combine direct samples with
//! scattered directions via the power heuristic. The dome distribution
//! accounts for the solid angle of each texel, including at the poles.
//! Visible emissive meshes are two-sided lights. Direct samples favor
//! bright, large triangles and bright regions of their emission maps.
//! Camera, bounce and shadow rays reject cutouts and sample fractional
//! surface coverage. Picking always uses the nearest positive coverage.
//! Enable [GpuPathTracer::transparent] for straight-alpha image output.
//! Attach opaque [OpenPBR finishes](GpuPathTracer::set_openpbr) to individual
//! instances. The ordinary shader omits these tables and scattering functions.
//! [GpuPathTracer::caustics] enables a focused photon pass. Light paths
//! and receiver queries run on the GPU and share a camera-independent map.
//! [GpuPathTracer::set_denoise] optionally filters the display and linear
//! image on the GPU, leaving the path sums and light passes untouched.
//!
//! Native hosts can use `GpuPathTracer::render_lighting` to capture ten
//! additive passes and optional [light groups](crate::trace::passes::LightGroups)
//! during the same integration. The ordinary viewport shader has no lighting
//! recorder. Group assignments and output storage are allocated on demand.

mod atlas;
#[cfg(any(not(target_arch = "wasm32"), feature = "browser"))]
mod capture;
#[cfg(all(target_arch = "wasm32", feature = "browser"))]
pub(crate) use capture::LightExport;
mod caustics;
mod emitters;
mod fiber;
mod guiding;
#[cfg(not(target_arch = "wasm32"))]
mod hardware;
mod importance;
mod openpbr;
mod pipeline;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod volume;
mod world;

use super::{Attachments, COLOR, GpuError};
use crate::{Camera, RenderError, Scene, renderer::validate};
#[cfg(not(target_arch = "wasm32"))]
use crate::{
    Frame, Renderer,
    gpu::{readback::Readback, texture},
};
use pipeline::{Pass, Pipelines};
use wgpu::{Buffer, Device, Queue, Texture};
pub(crate) use world::World;

#[derive(Clone, Default, PartialEq)]
struct Bindings {
    fibers: fiber::Models,
    openpbr: openpbr::Finishes,
}

#[derive(Clone, Copy, PartialEq)]
struct Settings {
    caustics: Option<crate::trace::Caustics>,
    guiding: Option<crate::trace::Guiding>,
    transparent: bool,
    camera: Camera,
    bounces: u32,
    seed: u32,
    glossy_filter: f32,
}

struct Image {
    attachments: Attachments,
    sum: Buffer,
    picks: Buffer,
}

impl Image {
    fn new(device: &Device, size: wgpu::Extent3d, transparent: bool) -> Result<Self, GpuError> {
        let pixels = u64::from(size.width) * u64::from(size.height);
        if pixels * 16 > device.limits().max_storage_buffer_binding_size {
            return Err(GpuError::Limit("trace accumulation buffer"));
        }
        let storage = |label, bytes| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: pixels * bytes,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        };
        Ok(Self {
            attachments: Attachments::new(device, size),
            sum: storage("Path radiance and center depth", 16),
            // A transparent pass also tracks covered camera samples.
            // Both planes share one binding to stay within WebGPU limits.
            picks: storage(
                "Path center keys and coverage",
                if transparent { 16 } else { 8 },
            ),
        })
    }
}

/// One progressive accumulator and BVH cache per viewport.
pub struct GpuPathTracer {
    /// Return straight-alpha color. Camera misses contribute zero coverage,
    /// while reflections and illumination still see the environment.
    pub transparent: bool,
    /// New paths per pixel per encode, from 1 through 4096.
    pub samples: u32,
    /// Maximum number of secondary rays per path, from 0 through 32.
    pub bounces: u32,
    /// Seed shared by all passes in a sequence.
    pub seed: u32,
    /// Minimum scattering density (per steradian) below which later glossy
    /// interactions are broadened. Defaults to 1.0. This reduces noise at the
    /// cost of softer caustics. Set to zero to disable path regularization.
    pub glossy_filter: f32,
    /// Train a diffuse path guide on the CPU and sample it in the GPU integrator.
    /// Training runs once per view. Further progressive passes share its table.
    /// Defaults to disabled, which uses the original shader and allocates no table.
    pub guiding: Option<crate::trace::Guiding>,
    /// Optional focused glass transport. Set before rendering, with up to
    /// 1,048,576 photons per map. A zero budget disables the pass.
    pub caustics: Option<crate::trace::Caustics>,
    device: Device,
    queue: Queue,
    adapter_name: Option<String>,
    pipelines: Pipelines,
    bindings: Bindings,
    volumes: volume::Grids,
    world: Option<World>,
    image: Option<Image>,
    settings: Option<Settings>,
    accumulated: u32,
    denoise: bool,
    #[cfg(not(target_arch = "wasm32"))]
    export: Option<(Texture, Readback)>,
}

fn check(samples: u32, bounces: u32) -> Result<(), GpuError> {
    if !(1..=4096).contains(&samples) {
        return Err(GpuError::Limit("expected 1..=4096 samples per pass"));
    }
    if bounces > 32 {
        return Err(GpuError::Limit("expected at most 32 bounces"));
    }
    Ok(())
}

impl GpuPathTracer {
    /// Create a standalone native tracer on the high-performance adapter.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn headless(samples: u32, bounces: u32) -> Result<Self, GpuError> {
        Self::open(samples, bounces, false)
    }

    /// Request experimental wgpu ray queries on the selected native backend. If the
    /// adapter lacks support or rejects the device request, fall back to
    /// the default GPU compute traversal. Check [Self::uses_ray_query].
    /// This opts into wgpu's experimental API risks, including possible
    /// driver or library bugs. Keep the default for untrusted workloads.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn headless_with_ray_query(samples: u32, bounces: u32) -> Result<Self, GpuError> {
        Self::open(samples, bounces, true)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open(samples: u32, bounces: u32, prefer_query: bool) -> Result<Self, GpuError> {
        check(samples, bounces)?;
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let info = adapter.get_info();
        let mut desc = wgpu::DeviceDescriptor::default();
        let limits = adapter.limits();
        desc.required_limits.max_buffer_size = limits.max_buffer_size;
        desc.required_limits.max_storage_buffer_binding_size =
            limits.max_storage_buffer_binding_size;
        let ray_query = prefer_query && hardware::request(&adapter, &mut desc);
        let (device, queue) = match pollster::block_on(adapter.request_device(&desc)) {
            Err(_) if ray_query => return Self::headless(samples, bounces),
            result => result?,
        };
        let mut tracer = Self::init_native(device, queue, samples, bounces, ray_query)?;
        tracer.adapter_name = Some(format!("{} ({:?})", info.name, info.backend));
        Ok(tracer)
    }

    /// Share a native host device and its matching queue.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_device(
        device: Device,
        queue: Queue,
        samples: u32,
        bounces: u32,
    ) -> Result<Self, GpuError> {
        pollster::block_on(Self::from_device_async(device, queue, samples, bounces))
    }

    /// Compile the compute and resolve pipelines on a native or browser device.
    pub async fn from_device_async(
        device: Device,
        queue: Queue,
        samples: u32,
        bounces: u32,
    ) -> Result<Self, GpuError> {
        Self::init(device, queue, samples, bounces, false).await
    }

    /// Use a shared native device explicitly created with experimental ray
    /// queries and acceleration structure limits. Other devices retain
    /// the portable compute path.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_device_with_ray_query(
        device: Device,
        queue: Queue,
        samples: u32,
        bounces: u32,
    ) -> Result<Self, GpuError> {
        let enabled = hardware::supported(device.features(), &device.limits());
        Self::init_native(device, queue, samples, bounces, enabled)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn init_native(
        device: Device,
        queue: Queue,
        samples: u32,
        bounces: u32,
        enabled: bool,
    ) -> Result<Self, GpuError> {
        if enabled {
            match pollster::block_on(Self::init(
                device.clone(),
                queue.clone(),
                samples,
                bounces,
                true,
            )) {
                // A driver can advertise support but reject a specific shader.
                Err(GpuError::Validation(_)) => (),
                result => return result,
            }
        }
        pollster::block_on(Self::init(device, queue, samples, bounces, false))
    }

    async fn init(
        device: Device,
        queue: Queue,
        samples: u32,
        bounces: u32,
        ray_query: bool,
    ) -> Result<Self, GpuError> {
        check(samples, bounces)?;
        if device.limits().max_storage_buffers_per_shader_stage < 8 {
            return Err(GpuError::Limit(
                "path tracing requires eight compute storage buffers",
            ));
        }
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipelines = Pipelines::new(&device, &queue, ray_query);
        let validation = scope.pop().await;
        if let Some(error) = validation.or(internal.pop().await) {
            return Err(GpuError::Validation(error.to_string()));
        }
        Ok(Self {
            device,
            queue,
            pipelines,
            bindings: Default::default(),
            volumes: Default::default(),
            transparent: false,
            samples,
            bounces,
            seed: 0,
            glossy_filter: 1.,
            guiding: None,
            caustics: None,
            adapter_name: None,
            settings: None,
            world: None,
            image: None,
            accumulated: 0,
            denoise: false,
            #[cfg(not(target_arch = "wasm32"))]
            export: None,
        })
    }

    pub fn adapter_name(&self) -> Option<&str> {
        self.adapter_name.as_deref()
    }
    /// True when the integrator delegates traversal to native ray queries.
    pub fn uses_ray_query(&self) -> bool {
        self.pipelines.ray_query
    }
    pub fn device(&self) -> &Device {
        &self.device
    }
    pub fn queue(&self) -> &Queue {
        &self.queue
    }
    /// Samples recorded, including pending submissions.
    pub fn accumulated_samples(&self) -> u32 {
        self.accumulated
    }
    /// Filter the scene-linear image before display grading and ordinary
    /// readback. Disabled by default. This changes only the next resolve,
    /// so switching it preserves every accumulated path. Use [Self::refresh]
    /// to update a paused viewport without sampling again.
    ///
    /// Additive lighting exports always use unfiltered contributions and beauty.
    pub fn set_denoise(&mut self, enabled: bool) {
        self.denoise = enabled;
    }

    /// Whether ordinary viewport and image resolves use spatial denoising.
    pub fn denoise(&self) -> bool {
        self.denoise
    }
    /// Discard history while retaining geometry and buffer allocations.
    pub fn reset(&mut self) {
        self.accumulated = 0;
    }
    pub fn picking_texture(&self) -> Option<&Texture> {
        self.image.as_ref().map(|i| &i.attachments.ids)
    }
    pub fn depth_texture(&self) -> Option<&Texture> {
        self.image.as_ref().map(|i| &i.attachments.depth)
    }
    pub fn linear_texture(&self) -> Option<&Texture> {
        self.image.as_ref().map(|i| &i.attachments.linear)
    }

    /// Add one pass, then resolve the running mean to a [COLOR] attachment.
    /// Pick keys and normalized depth come from the unjittered center ray.
    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        camera: &Camera,
        target: &Texture,
    ) -> Result<(), RenderError> {
        self.record(encoder, scene, camera, target, false)
    }

    /// Resolve the most recently recorded image again, without tracing rays.
    /// Supply the same scene and a same-size [COLOR] target. Submit after
    /// the original pass. A reset or a new image requires [Self::encode].
    pub fn refresh(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        target: &Texture,
    ) -> Result<(), RenderError> {
        if self.accumulated == 0 {
            return Err(GpuError::Limit("no accumulated paths to resolve").into());
        }
        Self::check_target(target)?;
        let image = self.image.as_ref().unwrap();
        if image.attachments.depth.size() != target.size() {
            return Err(GpuError::Target.into());
        }
        let mut globals = pipeline::Globals::new(
            scene,
            self.settings.unwrap(),
            self.world.as_ref().unwrap(),
            image,
        );
        globals.image[3] = self.accumulated;
        let uniform = globals.upload(&self.device);
        self.pipelines
            .display(encoder, &self.device, &uniform, image, target, self.denoise);
        Ok(())
    }

    fn record(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        camera: &Camera,
        target: &Texture,
        headless: bool,
    ) -> Result<(), RenderError> {
        let settings = self.prepare(scene, camera, target)?;
        let total = self
            .accumulated
            .checked_add(self.samples)
            .ok_or(GpuError::Limit("path count overflow"))?;
        self.pipelines.encode(
            encoder,
            Pass {
                device: &self.device,
                scene,
                settings,
                world: self.world.as_ref().unwrap(),
                image: self.image.as_ref().unwrap(),
                target,
                submit: headless.then_some(&self.queue),
                first: self.accumulated,
                count: self.samples,
            },
            self.denoise,
        );
        self.accumulated = total;
        Ok(())
    }

    fn check_target(target: &Texture) -> Result<(), GpuError> {
        if target.format() != COLOR
            || target.sample_count() != 1
            || target.mip_level_count() != 1
            || target.size().depth_or_array_layers != 1
            || target.dimension() != wgpu::TextureDimension::D2
            || !target
                .usage()
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
        {
            return Err(GpuError::Target);
        }
        Ok(())
    }

    fn prepare(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        target: &Texture,
    ) -> Result<Settings, RenderError> {
        validate(scene, camera)?;
        check(self.samples, self.bounces)?;
        if !self.glossy_filter.is_finite() || self.glossy_filter < 0. {
            return Err(GpuError::Limit("expected a finite, nonnegative glossy filter").into());
        }
        Self::check_target(target)?;
        let size = target.size();
        let settings = Settings {
            caustics: self.caustics,
            guiding: self.guiding,
            transparent: self.transparent,
            camera: *camera,
            seed: self.seed,
            bounces: self.bounces,
            glossy_filter: self.glossy_filter,
        };
        let mut changed = self.settings != Some(settings);
        if self.world.as_ref().is_none_or(|w| {
            w.bindings != self.bindings
                || !volume::same(&w.volumes, &self.volumes)
                || !w.matches(scene)
        }) {
            self.world = Some(World::with_media(
                &self.device,
                &self.queue,
                scene,
                self.world.as_ref(),
                self.uses_ray_query(),
                &self.bindings,
                &self.volumes,
            )?);
            changed = true;
            self.settings = None;
        }
        if self.image.as_ref().is_none_or(|i| {
            i.attachments.depth.size() != size
                || (self.transparent && i.picks.size() < i.sum.size())
        }) {
            self.image = Some(Image::new(&self.device, size, self.transparent)?);
            changed = true;
        }
        if changed {
            self.reset();
            self.settings = None;
            self.update_guide(scene, settings, size.width as f32 / size.height as f32)?;
            self.update_caustics(scene, settings)?;
            self.settings = Some(settings);
        }
        Ok(settings)
    }

    /// Native accumulation with readback. Use [Renderer::render_frame] for
    /// independent, frame-exact output between animation frames.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn render_progressive(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        frame: &mut Frame,
    ) -> Result<(), RenderError> {
        let color = self.export_target(frame)?;
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.record(&mut encoder, scene, camera, &color, true)?;
        self.read_frame(encoder, frame)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn export_target(&mut self, frame: &Frame) -> Result<Texture, RenderError> {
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
        Ok(self.export.as_ref().unwrap().0.clone())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read_frame(
        &self,
        mut encoder: wgpu::CommandEncoder,
        frame: &mut Frame,
    ) -> Result<(), RenderError> {
        let a = &self.image.as_ref().unwrap().attachments;
        let (color, readback) = self.export.as_ref().unwrap();
        readback.copy(&mut encoder, color, &a.linear, &a.ids, &a.depth);
        self.queue.submit([encoder.finish()]);
        readback.read(&self.device, frame)?;
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Renderer for GpuPathTracer {
    fn render_frame(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        frame: &mut Frame,
    ) -> Result<(), RenderError> {
        self.reset();
        self.render_progressive(scene, camera, frame)
    }
}

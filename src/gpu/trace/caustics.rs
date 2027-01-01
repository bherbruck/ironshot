//! Forward transport on the same BVH or ray-query device as the camera.
//! The CPU samples lights and apertures. Only initial rays cross the bus.
//! Sampling the map as an integer texture keeps the camera shader within
//! the baseline eight storage-buffer bindings.

use super::{
    GpuError, GpuPathTracer, Settings,
    pipeline::{Globals, entry, texture},
};
use crate::{PathTracer, Scene, trace::Caustics};
use wgpu::{
    BufferUsages,
    util::{BufferInitDescriptor, DeviceExt},
};

pub(super) struct Map {
    pub view: wgpu::TextureView,
    radius: f32,
    options: Caustics,
    seed: u32,
}

struct Layout {
    mask: u32,
    size: wgpu::Extent3d,
    bytes: u64,
}

impl Layout {
    fn new(options: Caustics, limits: &wgpu::Limits) -> Result<Self, GpuError> {
        let count = options.photons;
        if count > 1 << 20 {
            return Err(GpuError::Limit("at most 1048576 caustic photons"));
        }
        if options.max_interfaces < 2
            || options.radius < 0.
            || (options.radius != 0. && !options.radius.powi(2).is_normal())
        {
            return Err(GpuError::Limit("invalid caustic radius or interface limit"));
        }
        let buckets = count.next_power_of_two();
        // A multiple of 16 texels keeps the pitch 256-byte aligned.
        let width = buckets.clamp(16, 2048);
        let height = (1 + buckets + 4 * count).div_ceil(width);
        let bytes = u64::from(width) * u64::from(height) * 16;
        // Padded deposits are always larger than the launch buffer.
        if bytes
            > limits
                .max_storage_buffer_binding_size
                .min(limits.max_buffer_size)
            || width.max(height) > limits.max_texture_dimension_2d
            || limits.max_sampled_textures_per_shader_stage < 5
        {
            return Err(GpuError::Limit("photon map exceeds device limits"));
        }
        Ok(Self {
            mask: buckets - 1,
            bytes,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        })
    }
}

impl GpuPathTracer {
    /// Number of launch slots in the prepared caustic pass, including misses.
    /// The hit count remains on the device.
    pub fn caustic_launches(&self) -> u32 {
        self.world
            .as_ref()
            .and_then(|w| w.caustics.as_ref())
            .map_or(0, |m| m.options.photons)
    }

    /// World-space filter radius of the prepared pass, including automatic sizing.
    pub fn caustic_radius(&self) -> Option<f32> {
        self.world
            .as_ref()
            .and_then(|w| w.caustics.as_ref())
            .map(|m| m.radius)
    }

    pub(super) fn update_caustics(
        &mut self,
        scene: &Scene,
        settings: Settings,
    ) -> Result<(), GpuError> {
        let world = self.world.as_mut().expect("prepared GPU world");
        let Some(options) = settings.caustics.filter(|c| c.photons != 0) else {
            world.caustics = None;
            return Ok(());
        };
        // The world tracks geometry, media and emitter changes. Reuse
        // across different cameras, targets and bounce budgets.
        if world
            .caustics
            .as_ref()
            .is_some_and(|m| m.options == options && m.seed == settings.seed)
        {
            return Ok(());
        }
        world.caustics = None;
        let device = &self.device;
        let layout = Layout::new(options, &device.limits())?;
        let sampler = PathTracer {
            samples: 1,
            bounces: 0,
            seed: settings.seed,
        };
        let Some((radius, rays)) = sampler.caustic_launches(scene, options) else {
            return Ok(());
        };
        let launches = device.create_buffer_init(&BufferInitDescriptor {
            label: Some("Focused photon launches"),
            contents: bytemuck::cast_slice(&rays),
            usage: BufferUsages::STORAGE,
        });
        drop(rays);
        let deposits = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Photon deposits and bucket heads"),
            size: layout.bytes,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let interfaces = u32::from(options.max_interfaces);
        let header = [radius.to_bits(), layout.mask, interfaces, 0];
        // The remaining bucket heads start at WebGPU's guaranteed zero.
        self.queue
            .write_buffer(&deposits, 0, bytemuck::cast_slice(&header));
        let table = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Caustic photon map"),
            size: layout.size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let pipeline = self.pipelines.photon_pass(device, world);
        let mut globals = Globals::new(scene, settings, world, self.image.as_ref().unwrap());
        globals.sampling = [0, header[0], header[1], header[2]];
        globals.image[3] = options.photons;
        // Submit bounded batches in queue order. No mapping, polling or
        // host-side synchronization is needed before the first camera pass.
        let batch = if world.volumes.is_empty() {
            65536
        } else {
            16384
        };
        for first in (0..options.photons).step_by(batch as usize) {
            globals.image[2] = first;
            let count = batch.min(options.photons - first);
            let uniform = device.create_buffer_init(&BufferInitDescriptor {
                label: Some("Photon settings"),
                contents: bytemuck::bytes_of(&globals),
                usage: BufferUsages::UNIFORM,
            });
            let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Photon inputs"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    entry(0, &uniform),
                    entry(1, &world.objects),
                    entry(2, &world.lights),
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: world.acceleration.binding(),
                    },
                    entry(4, &world.triangles),
                    entry(9, &world.atlas),
                    texture(12, &self.pipelines.sobol),
                    entry(15, &launches),
                    entry(16, &deposits),
                ],
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Trace caustics"),
                    ..Default::default()
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bindings, &[]);
                pass.dispatch_workgroups(count.div_ceil(64), 1, 1);
            }
            if first + count == options.photons {
                encoder.copy_buffer_to_texture(
                    wgpu::TexelCopyBufferInfo {
                        buffer: &deposits,
                        layout: wgpu::TexelCopyBufferLayout {
                            bytes_per_row: Some(layout.size.width * 16),
                            ..Default::default()
                        },
                    },
                    table.as_image_copy(),
                    layout.size,
                );
            }
            self.queue.submit([encoder.finish()]);
        }
        world.caustics = Some(Map {
            options,
            seed: settings.seed,
            radius,
            view: table.create_view(&Default::default()),
        });
        Ok(())
    }
}

use super::*;
use crate::{Camera, Projection};
use bytemuck::{Pod, Zeroable};
use wgpu::{Buffer, BufferUsages, ComputePipeline, util::DeviceExt};

pub(super) fn kernels<const N: usize>(
    device: &Device,
    names: [&str; N],
) -> Result<[ComputePipeline; N], GpuError> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Matte coverage"),
        source: wgpu::ShaderSource::Wgsl(
            concat!(
                include_str!("../trace/geometry.wgsl"),
                "\n",
                include_str!("../trace/atlas.wgsl"),
                "\n",
                include_str!("../lighting.wgsl"),
                "\n",
                include_str!("../sampler.wgsl"),
                "\n",
                include_str!("../trace/scatter.wgsl"),
                "\n",
                include_str!("../trace/alpha.wgsl"),
                "\n",
                include_str!("coverage.wgsl"),
                "\n",
                include_str!("surface.wgsl")
            )
            .into(),
        ),
    });
    let pipeline = |name| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(name),
            layout: None,
            module: &shader,
            entry_point: Some(name),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let kernels = names.map(pipeline);
    if let Some(error) = pollster::block_on(scope.pop()) {
        return Err(GpuError::Validation(error.to_string()));
    }

    Ok(kernels)
}

pub(super) struct Pipelines {
    sum: ComputePipeline,
    rank: ComputePipeline,
    net: wgpu::TextureView,
}

impl Pipelines {
    pub fn new(device: &Device, queue: &Queue) -> Result<Self, GpuError> {
        let [sum, rank] = kernels(device, ["accumulate", "rank"])?;
        let net = &crate::trace::NET[..64];
        let net = device
            .create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some("Matte camera Sobol net"),
                    size: wgpu::Extent3d {
                        width: net[0].len() as u32,
                        height: net.len() as u32,
                        depth_or_array_layers: 1,
                    },
                    format: wgpu::TextureFormat::R16Uint,
                    dimension: wgpu::TextureDimension::D2,
                    mip_level_count: 1,
                    sample_count: 1,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                bytemuck::cast_slice(net.as_flattened()),
            )
            .create_view(&Default::default());
        Ok(Self { sum, rank, net })
    }
}

pub(super) struct Tap {
    camera: Camera,
    weight: f32,
    world: Arc<World>,
    materials: Buffer,
}

impl Tap {
    pub fn new(
        device: &Device,
        view: View<'_>,
        world: Arc<World>,
        weight: f32,
        material_id: &impl Fn(&Instance) -> u32,
    ) -> Result<Self, GpuError> {
        // World indexes objects in visible instance order.
        let mut ids = view
            .scene
            .instances
            .iter()
            .filter(|i| i.visible)
            .map(material_id)
            .collect::<Vec<_>>();
        if ids.contains(&0) {
            return Err(GpuError::Validation(
                "matte material ID zero denotes background".into(),
            ));
        }
        if ids.is_empty() {
            ids.push(0);
        }
        let materials = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Material IDs"),
            contents: bytemuck::cast_slice(&ids),
            usage: BufferUsages::STORAGE,
        });
        Ok(Self {
            camera: *view.camera,
            weight,
            world,
            materials,
        })
    }
}

// Same layout as trace/geometry.wgsl. Only the camera is shared with
// beauty shading. The ambient and count lanes carry matte-specific data.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Globals {
    vp: [f32; 16],
    eye: [f32; 4],
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    ambient: [f32; 4],
    studio: [f32; 4],
    background: [f32; 4],
    counts: [u32; 4],
    image: [u32; 4],
    panorama: [f32; 4],
    sampling: [u32; 4],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Bin {
    ids: [u32; 2],
    weights: [f32; 2],
}
type Pixel = [Bin; 6];

pub(super) fn globals(
    device: &Device,
    camera: Camera,
    size: [u32; 2],
    counts: [u32; 4],
    paths: [u32; 2],
    weight: f32,
) -> Buffer {
    let [width, height] = size;
    let aspect = width as f32 / height as f32;
    let forward = camera.forward();
    let right = forward.cross(camera.up.normalize()).normalize();
    let up = right.cross(forward);
    let (scale, focus) = match camera.projection {
        Projection::Perspective { fov_y } => (
            (0.5 * fov_y).tan(),
            camera
                .focus_distance
                .unwrap_or_else(|| camera.eye.distance(camera.target)),
        ),
        Projection::Orthographic { height } => (0.5 * height, 0.),
    };
    let globals = Globals {
        vp: camera.view_projection(aspect).to_cols_array(),
        eye: camera.eye.extend(focus).into(),
        forward: forward.extend(camera.lens_radius).into(),
        right: (right * (scale * aspect)).extend(camera.near).into(),
        up: (up * scale).extend(camera.far).into(),
        ambient: [weight, 0., 0., 0.],
        counts,
        image: [width, height, paths[0], paths[1]],
        sampling: [
            0,
            0,
            (1. / width as f32).to_bits(),
            (1. / height as f32).to_bits(),
        ],
        ..Globals::zeroed()
    };
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Matte camera"),
        contents: bytemuck::bytes_of(&globals),
        usage: BufferUsages::UNIFORM,
    })
}

pub(super) struct Batch<'a> {
    device: &'a Device,
    queue: &'a Queue,
    size: [u32; 2],
    samples: u32,
    capacity: u32,
    pixels: u32,
    bins: Buffer,
    ranks: Buffer,
    staging: Buffer,
}

impl<'a> Batch<'a> {
    pub fn new(
        device: &'a Device,
        queue: &'a Queue,
        size: [u32; 2],
        samples: u32,
        capacity: u32,
        max_count: u32,
    ) -> Result<Self, GpuError> {
        let limits = device.limits();
        let bytes = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size)
            .min(32 << 20);
        let stride = u64::from(capacity) * size_of::<Bin>() as u64;
        let pixels = ((bytes / stride) as u32)
            .min(max_count)
            .min(
                limits
                    .max_compute_workgroups_per_dimension
                    .saturating_mul(64),
            )
            .min(4_194_304 / samples);
        if pixels == 0 {
            return Err(GpuError::Limit(
                "matte histogram exceeds the per-batch storage budget",
            ));
        }
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let n = u64::from(pixels);
        let results = n * size_of::<Pixel>() as u64;
        let bins = buffer(
            "Matte contributions",
            n * stride,
            BufferUsages::STORAGE | BufferUsages::COPY_DST,
        );
        let ranks = buffer(
            "Ranked mattes",
            results,
            BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        );
        let staging = buffer(
            "Matte readback",
            results,
            BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        );
        Ok(Self {
            device,
            queue,
            size,
            samples,
            capacity,
            pixels,
            bins,
            ranks,
            staging,
        })
    }

    pub fn record(&self, pipelines: &Pipelines, taps: &[Tap], start: u32, remaining: u32) -> u32 {
        let count = self.pixels.min(remaining);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.clear_buffer(&self.bins, 0, None);
        for (index, tap) in taps.iter().enumerate() {
            let world = &tap.world;
            let globals = globals(
                self.device,
                tap.camera,
                self.size,
                [self.capacity, world.node_count, start, index as u32],
                [self.samples, count],
                tap.weight,
            );
            dispatch(
                self.device,
                &mut encoder,
                &pipelines.sum,
                &[
                    binding(0, &globals),
                    binding(1, &world.objects),
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: world.acceleration.binding(),
                    },
                    binding(4, &world.triangles),
                    binding(9, &world.atlas),
                    wgpu::BindGroupEntry {
                        binding: 12,
                        resource: wgpu::BindingResource::TextureView(&pipelines.net),
                    },
                    binding(13, &tap.materials),
                    binding(14, &self.bins),
                ],
                count,
            );
            if index + 1 == taps.len() {
                dispatch(
                    self.device,
                    &mut encoder,
                    &pipelines.rank,
                    &[
                        binding(0, &globals),
                        binding(14, &self.bins),
                        binding(15, &self.ranks),
                    ],
                    count,
                );
            }
        }
        encoder.copy_buffer_to_buffer(
            &self.ranks,
            0,
            &self.staging,
            0,
            u64::from(count) * size_of::<Pixel>() as u64,
        );
        self.queue.submit([encoder.finish()]);
        count
    }

    pub fn collect(
        &self,
        output: &mut (Vec<Coverage>, Vec<Coverage>),
        start: u32,
        count: u32,
    ) -> Result<Option<(u32, u32)>, GpuError> {
        read(self.device, &self.staging, count, |pixels| {
            unpack(output, start, pixels)
        })
    }
}

pub(super) fn dispatch(
    device: &Device,
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &ComputePipeline,
    entries: &[wgpu::BindGroupEntry<'_>],
    count: u32,
) {
    let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Matte inputs"),
        layout: &pipeline.get_bind_group_layout(0),
        entries,
    });
    let mut pass = encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &bindings, &[]);
    pass.dispatch_workgroups(count.div_ceil(64), 1, 1);
}

pub(super) fn read<T: Pod, R>(
    device: &Device,
    staging: &Buffer,
    count: u32,
    unpack: impl FnOnce(&[T]) -> R,
) -> Result<R, GpuError> {
    let end = u64::from(count) * size_of::<T>() as u64;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    staging.map_async(wgpu::MapMode::Read, ..end, move |result| {
        let _ = tx.send(result);
    });
    let result = (|| {
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| GpuError::Readback(e.to_string()))?;
        rx.try_recv()
            .map_err(|e| GpuError::Readback(e.to_string()))?
            .map_err(|e| GpuError::Readback(e.to_string()))?;
        let bytes = staging
            .get_mapped_range(..end)
            .map_err(|e| GpuError::Readback(e.to_string()))?;
        Ok(unpack(bytemuck::cast_slice(&bytes)))
    })();
    staging.unmap();
    result
}

pub(super) fn binding(binding: u32, buffer: &Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

fn unpack(
    output: &mut (Vec<Coverage>, Vec<Coverage>),
    start: u32,
    pixels: &[Pixel],
) -> Option<(u32, u32)> {
    let mut first = None;
    let mut last = 0;
    for (offset, pixel) in pixels.iter().enumerate() {
        let index = start + offset as u32;
        if pixel[0].weights[0] < 0. {
            first.get_or_insert(index);
            last = index;
            continue;
        }
        let layer = |i: usize| Coverage(pixel.map(|bin| (bin.ids[i], bin.weights[i])));
        output.0[index as usize] = layer(0);
        output.1[index as usize] = layer(1);
    }
    first.map(|begin| (begin, last - begin + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_span_keeps_absolute_indices_and_preserves_successful_neighbors() {
        let mut output = (vec![Coverage::default(); 10], vec![Coverage::default(); 10]);
        let mut pixel = Pixel::zeroed();
        pixel[0] = Bin {
            ids: [u32::MAX, 7],
            weights: [0.4, 0.8],
        };
        pixel[1] = Bin {
            ids: [8, 0],
            weights: [0.4, 0.],
        };
        let mut failed = Pixel::zeroed();
        failed[0].weights = [-1.; 2];
        assert_eq!(
            unpack(&mut output, 2, &[pixel, failed, pixel, failed, pixel]),
            Some((3, 3))
        );
        assert_eq!(output.0[2].0[0], (u32::MAX, 0.4));
        assert_eq!(output.1[6].0[0], (7, 0.8));
        assert_eq!(output.0[3].0[0], (0, 0.));
        assert_eq!(unpack(&mut output, 3, &[pixel; 3]), None);
        assert_eq!(output.0[5].0[1], (8, 0.4));
        assert_eq!(output.1[5].0[1], (0, 0.));
        assert_eq!(output.1[7].0[0], (0, 0.));
    }
}

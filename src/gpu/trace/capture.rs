//! Single-integration native lighting capture. Keep the picking plane resident
//! for the full film, but reuse one bounded row band for all extra channels.
use super::{GpuError, GpuPathTracer, Image, Pass, pipeline::Globals};
use crate::{
    Camera, Frame, RenderError, Scene,
    trace::passes::{LightGroups, LightPass, LightPasses, LightSource},
};
use glam::Vec3;
use std::sync::mpsc;
use wgpu::{Buffer, BufferUsages, Device, Queue};

const INTERACTIONS: usize = LightPass::ALL.len();
const MAX_GROUPS: usize = 32;
const MAX_STAGING: u64 = 64 << 20;

struct Capture {
    offset: u64,
    row_bytes: u64,
    rows: u32,
    staging: Buffer,
}

impl GpuPathTracer {
    /// Render an independent native frame and its ten additive light passes.
    /// Optional source groups form a second additive decomposition. All
    /// channels use the same paths as beauty, including dispersion replays.
    /// The linear frame plane and passes retain full f32 precision.
    ///
    /// This starts a new accumulation. A later ordinary progressive pass can
    /// refine beauty, but does not modify the returned lighting snapshot.
    pub fn render_lighting(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        frame: &mut Frame,
        groups: Option<&LightGroups>,
    ) -> Result<LightPasses, RenderError> {
        let size = [frame.width(), frame.height()];
        let error = |e| RenderError::Backend(Box::new(e));
        if let Some(groups) = groups {
            groups.validate(scene).map_err(error)?;
        }
        let target = self.export_target(frame)?;
        let settings = self.prepare(scene, camera, &target)?;
        let mut layers = match groups {
            Some(config) => LightPasses::new_grouped(size, config),
            None => LightPasses::new(size),
        }
        .map_err(error)?;
        self.reset();
        let image = self.image.as_mut().unwrap();
        let world = self.world.as_ref().unwrap();
        let pipeline = self.pipelines.lighting(&self.device, world)?;
        let capture = Capture::new(
            &self.device,
            &self.queue,
            image,
            scene,
            groups,
            self.transparent,
        )?;
        let pass = Pass {
            device: &self.device,
            scene,
            settings,
            world,
            image,
            target: &target,
            submit: Some(&self.queue),
            first: 0,
            count: self.samples,
        };
        let mut globals = Globals::new(scene, settings, world, image);
        let [width, height] = size;
        let paths = if world.dispersive { 3 } else { 1 };
        frame.enable_linear();
        for y in (0..height).step_by(capture.rows as usize) {
            let rows = capture.rows.min(height - y);
            let bytes = u64::from(rows) * capture.row_bytes;
            // Finish the entire sample range before reusing a row band.
            // Split expensive shots into separately schedulable submissions.
            let chunk = (8_388_608 / paths / width / rows).clamp(1, 128);
            globals.sampling[1] = y;
            for first in (0..self.samples).step_by(chunk as usize) {
                globals.image[2] = first;
                globals.image[3] = chunk.min(self.samples - first);
                let mut encoder = self.device.create_command_encoder(&Default::default());
                let uniform =
                    self.pipelines
                        .dispatch(&mut encoder, &pass, pipeline, &globals, rows);
                if self.samples - first <= chunk {
                    encoder.copy_buffer_to_buffer(
                        &image.picks,
                        capture.offset,
                        &capture.staging,
                        0,
                        bytes,
                    );
                    if y + rows == height {
                        self.pipelines.display(
                            &mut encoder,
                            &self.device,
                            &uniform,
                            image,
                            &target,
                        );
                    }
                }
                self.queue.submit([encoder.finish()]);
            }
            capture.read(
                &self.device,
                bytes,
                (width * y) as usize,
                &mut frame.linear,
                &mut layers,
            )?;
        }
        // Preserve the f32 film from the integrator while resolving the
        // display and pick attachments through the normal readback path.
        let linear = std::mem::take(&mut frame.linear);
        let result = self.read_frame(
            self.device.create_command_encoder(&Default::default()),
            frame,
        );
        frame.linear = linear;
        result?;
        self.accumulated = self.samples;
        Ok(layers)
    }
}

impl Capture {
    fn new(
        device: &Device,
        queue: &Queue,
        image: &mut Image,
        scene: &Scene,
        groups: Option<&LightGroups>,
        transparent: bool,
    ) -> Result<Self, GpuError> {
        let size = image.attachments.depth.size();
        let pixels = u64::from(size.width) * u64::from(size.height);
        let header = pixels * if transparent { 16 } else { 8 };
        let count = groups.map_or(0, |g| g.names().len());
        if count > MAX_GROUPS {
            return Err(GpuError::Limit("too many GPU light groups"));
        }
        let channels = (INTERACTIONS + count) as u32;
        // The first word gives the pass count and data offset in vec2u
        // units. The table follows Light::all and World::new exactly.
        let mut table = vec![[channels, 0]];
        if let Some(groups) = groups {
            let lights = &scene.lighting;
            let mut assign = |source| table.push([groups.slot(source) as u32, 0]);
            assign(LightSource::Environment);
            assign(LightSource::Background);
            for index in 0..lights.lights.len() {
                assign(LightSource::Directional(index));
            }
            for index in 0..lights.punctual.len() {
                assign(LightSource::Punctual(index));
            }
            for index in 0..lights.areas.len() {
                assign(LightSource::Area(index));
            }
            for part in scene.instances.iter().filter(|p| p.visible) {
                assign(LightSource::Mesh(part.id));
            }
        }
        let offset = header + table.len() as u64 * 8;
        let row_bytes = u64::from(size.width) * u64::from(1 + channels) * 16;
        let limits = device.limits();
        let max_buffer = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let available = max_buffer.saturating_sub(offset).min(MAX_STAGING);
        // Whole workgroups except at the bottom of the film. Padding any
        // intermediate band would trace a row twice and overrun the scratch.
        let capacity = (available / row_bytes) as u32;
        let rows = if capacity >= size.height {
            size.height
        } else {
            capacity / 8 * 8
        };
        if rows == 0 {
            return Err(GpuError::Limit("lighting capture row band"));
        }
        table[0][1] = (offset / 8) as u32;
        let bytes = u64::from(rows) * row_bytes;
        if image.picks.size() < offset + bytes
            || !image.picks.usage().contains(BufferUsages::COPY_SRC)
        {
            image.picks = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Path keys, light assignments and lighting band"),
                size: offset + bytes,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        queue.write_buffer(&image.picks, header, bytemuck::cast_slice(&table));
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Path lighting readback"),
            size: bytes,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            offset,
            row_bytes,
            rows,
            staging,
        })
    }

    fn read(
        &self,
        device: &Device,
        bytes: u64,
        start: usize,
        beauty: &mut [Vec3],
        layers: &mut LightPasses,
    ) -> Result<(), GpuError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.staging
            .map_async(wgpu::MapMode::Read, ..bytes, move |status| {
                let _ = tx.send(status);
            });
        let result = (|| {
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|e| GpuError::Readback(e.to_string()))?;
            rx.try_recv()
                .map_err(|e| GpuError::Readback(e.to_string()))?
                .map_err(|e| GpuError::Readback(e.to_string()))?;
            let data = self
                .staging
                .get_mapped_range(..bytes)
                .map_err(|e| GpuError::Readback(e.to_string()))?;
            let groups = layers.group_names().len();
            let stride = (1 + INTERACTIONS + groups) * 16;
            let mut source = [Vec3::ZERO; MAX_GROUPS];
            for (i, pixel) in data.chunks_exact(stride).enumerate() {
                let records = pixel.as_chunks::<4>().0;
                let divisor = f32::from_le_bytes(records[3]).max(1.);
                let value = |slot: usize| {
                    let rgb = &records[slot * 4..];
                    Vec3::new(
                        f32::from_le_bytes(rgb[0]),
                        f32::from_le_bytes(rgb[1]),
                        f32::from_le_bytes(rgb[2]),
                    ) / divisor
                };
                beauty[start + i] = value(0);
                let passes = std::array::from_fn(|k| value(1 + k));
                for (k, group) in source[..groups].iter_mut().enumerate() {
                    *group = value(1 + INTERACTIONS + k);
                }
                layers.set_pixel(start + i, passes, &source[..groups]);
            }
            Ok(())
        })();
        self.staging.unmap();
        result
    }
}

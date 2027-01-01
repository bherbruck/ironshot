//! The GPU uses the CPU trainer's frozen directional distributions.
use super::{GpuError, GpuPathTracer, Settings};
use crate::{PathTracer, Scene};
use wgpu::util::DeviceExt;

impl GpuPathTracer {
    /// Number of directional distributions in the last prepared view.
    pub fn guiding_cells(&self) -> usize {
        self.world.as_ref().map_or(0, |world| world.guide_cells)
    }

    pub(super) fn update_guide(
        &mut self,
        scene: &Scene,
        settings: Settings,
        aspect: f32,
    ) -> Result<(), GpuError> {
        let world = self.world.as_mut().expect("prepared GPU world");
        world.guide = None;
        world.guide_cells = 0;
        let Some(options) = settings.guiding else {
            return Ok(());
        };
        if !options.cell_size.is_finite() || options.cell_size < 0. || !options.strength.is_finite()
        {
            return Err(GpuError::Limit("invalid guiding settings"));
        }
        if settings.bounces == 0 || options.paths == 0 || options.strength <= 0. {
            return Ok(());
        }
        let tracer = PathTracer {
            samples: 1,
            bounces: settings.bounces,
            seed: settings.seed,
        };
        let mut training = tracer.prepare(scene);
        for (&i, &model) in &self.bindings.fibers {
            training = training
                .with_fiber(i, model)
                .map_err(|_| GpuError::Limit("invalid fiber for path guiding"))?;
        }
        for (&i, &finish) in &self.bindings.openpbr {
            training = training
                .with_openpbr(i, finish)
                .map_err(|_| GpuError::Limit("invalid OpenPBR finish for path guiding"))?;
        }
        for grid in &self.volumes {
            training = training.with_volume(grid.clone());
        }
        let guide = training.with_guiding(&settings.camera, aspect, options);
        let Some(mut words) = guide.packed_guiding() else {
            return Ok(());
        };
        // Integer texels preserve CDF bits and leave the eight portable storage slots free.
        const WIDTH: u32 = 1024;
        let height = (words.len() as u32).div_ceil(WIDTH);
        let limits = self.device.limits();
        if WIDTH.max(height) > limits.max_texture_dimension_2d
            || limits.max_sampled_textures_per_shader_stage < 4
        {
            return Err(GpuError::Limit("path guide texture exceeds device limits"));
        }
        words.resize((WIDTH * height) as usize, 0);
        let texture = self.device.create_texture_with_data(
            &self.queue,
            &wgpu::TextureDescriptor {
                label: Some("Diffuse path guide"),
                size: wgpu::Extent3d {
                    width: WIDTH,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Uint,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&words),
        );
        world.guide = Some(texture.create_view(&Default::default()));
        world.guide_cells = guide.guiding_cells();
        Ok(())
    }
}

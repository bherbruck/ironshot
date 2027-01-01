//! Independent, asynchronous offscreen capture. JS owns one job per still
//! and can discard it between bands without borrowing the viewport or player.
use super::{Camera, Capture, GpuError, GpuPathTracer, RenderError, Scene, scanlines::Scanlines};
use crate::gpu::{COLOR, texture};
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use web_sys::js_sys::Promise;

pub(crate) struct LightExport {
    tracer: GpuPathTracer,
    scene: Scene,
    target: wgpu::Texture,
    capture: Capture,
    file: Scanlines,
    pub rows_written: u32,
}

impl GpuPathTracer {
    pub(crate) fn light_export(
        &self,
        scene: &Scene,
        camera: &Camera,
        [width, height]: [u32; 2],
        samples: u32,
        transparent: bool,
    ) -> Result<LightExport, RenderError> {
        // Bound the final Blob (136 bytes/pixel) as well as the GPU film.
        if width == 0 || height == 0 || width.max(height) > 1920 || samples > 512 {
            return Err(GpuError::Limit(
                "lighting export requires 1–1920 pixels per edge and 1–512 samples",
            )
            .into());
        }
        let mut tracer = Self {
            samples,
            transparent,
            bounces: self.bounces,
            seed: self.seed,
            glossy_filter: self.glossy_filter,
            guiding: self.guiding,
            caustics: self.caustics,
            device: self.device.clone(),
            queue: self.queue.clone(),
            adapter_name: None,
            pipelines: self.pipelines.clone(),
            bindings: self.bindings.clone(),
            volumes: self.volumes.clone(),
            image: None,
            world: None,
            settings: None,
            accumulated: 0,
            denoise: false,
        };
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let target = texture(&self.device, size, COLOR);
        tracer.prepare(scene, camera, &target)?;
        let image = tracer.image.as_mut().unwrap();
        let mut capture = Capture::new(&self.device, &self.queue, image, scene, None, transparent)?;
        // Return control to the event loop between short strips, even for
        // narrow films at high sample counts. Never split an 8-row workgroup.
        let budget = (2_097_152 / samples / width / 8).max(1) * 8;
        capture.rows = capture.rows.min(budget);
        Ok(LightExport {
            tracer,
            scene: scene.clone(),
            target,
            capture,
            file: Scanlines::new(width, height, samples),
            rows_written: 0,
        })
    }
}

impl LightExport {
    pub async fn next(&mut self) -> Result<Vec<u8>, JsValue> {
        let y = self.rows_written;
        let height = self.target.height();
        if y == height {
            return Err("Lighting export already complete".into());
        }
        let pipeline = self
            .tracer
            .pipelines
            .lighting(&self.tracer.device, self.tracer.world.as_ref().unwrap())
            .await
            .map_err(|e| e.to_string())?;
        let bytes = self
            .capture
            .submit(&self.tracer, &self.scene, &self.target, pipeline, y);
        let buffer = &self.capture.staging;
        let mapped = Promise::new(&mut |resolve, reject| {
            buffer.map_async(wgpu::MapMode::Read, ..bytes, move |result| match result {
                Ok(()) => {
                    let _ = resolve.call0(&JsValue::UNDEFINED);
                }
                Err(error) => {
                    let _ =
                        reject.call1(&JsValue::UNDEFINED, &JsValue::from_str(&error.to_string()));
                }
            });
        });
        JsFuture::from(mapped).await?;
        let result = (|| {
            let data = buffer
                .get_mapped_range(..bytes)
                .map_err(|e| e.to_string())?;
            self.file.band(y, &data).map_err(|e| e.to_string())
        })();
        buffer.unmap();
        let data = result?;
        self.rows_written = (y + self.capture.rows).min(height);
        Ok(data)
    }
}

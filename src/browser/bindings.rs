use super::{Shot, View, surface::SurfaceRenderer};
use crate::{Camera, Frame, Rasterizer};
use wasm_bindgen::{Clamped, prelude::*};
use web_sys::{HtmlCanvasElement, ImageData};

/// A reusable, CPU or WebGPU ready animation. The device has a separate lifetime.
#[wasm_bindgen]
pub struct Player {
    shot: Shot,
    camera: Camera,
    cpu: Rasterizer,
    frame: Option<Frame>,
}
#[wasm_bindgen]
impl Player {
    #[wasm_bindgen(constructor)]
    pub fn new(name: &str) -> Result<Player, JsValue> {
        let shot = Shot::example(name)?;
        Ok(Self {
            shot,
            camera: Camera::default(),
            cpu: Rasterizer::default(),
            frame: None,
        })
    }

    pub fn example(&mut self, name: &str) -> Result<(), JsValue> {
        self.shot = Shot::example(name)?;
        Ok(())
    }

    pub fn open(&mut self, name: &str, bytes: &[u8]) -> Result<(), JsValue> {
        self.shot = Shot::open(name, bytes)?;
        Ok(())
    }

    pub fn parts(&self) -> usize {
        self.shot.scene.instances.len()
    }
    pub fn triangles(&self) -> usize {
        self.shot
            .scene
            .instances
            .iter()
            .map(|i| i.mesh.indices().len())
            .sum()
    }

    pub fn pose(
        &mut self,
        phase: f32,
        aspect: f32,
        yaw: f32,
        pitch: f32,
        zoom: f32,
        ortho: bool,
    ) -> Result<(), JsValue> {
        if ![phase, aspect, yaw, pitch, zoom]
            .into_iter()
            .all(f32::is_finite)
            || aspect <= 0.
            || zoom <= 0.
        {
            return Err("Invalid view".into());
        }
        self.camera = self.shot.sample(
            phase,
            View {
                aspect,
                yaw,
                pitch,
                zoom,
                ortho,
            },
        );
        if !self.camera.is_valid() {
            return Err("Invalid camera for these model bounds".into());
        }
        Ok(())
    }

    pub fn pixels(&mut self, width: u32, height: u32) -> Result<ImageData, JsValue> {
        if width.saturating_mul(height) > 8_388_608 {
            return Err("Canvas exceeds eight megapixels".into());
        }
        if self
            .frame
            .as_ref()
            .is_none_or(|f| f.width() != width || f.height() != height)
        {
            self.frame = Some(Frame::new(width, height).map_err(|e| e.to_string())?);
        }
        let frame = self.frame.as_mut().unwrap();
        self.cpu.render(&self.shot.scene, &self.camera, frame);
        ImageData::new_with_u8_clamped_array_and_sh(Clamped(frame.rgba()), width, height)
    }
}

#[wasm_bindgen]
pub struct WebGpu(SurfaceRenderer);

#[wasm_bindgen]
impl WebGpu {
    pub async fn attach(canvas: HtmlCanvasElement) -> Result<WebGpu, JsValue> {
        Ok(Self(SurfaceRenderer::new(canvas).await?))
    }
    pub fn draw(&mut self, player: &Player, width: u32, height: u32) -> Result<(), JsValue> {
        self.0
            .draw(&player.shot.scene, &player.camera, width, height)?;
        Ok(())
    }
}

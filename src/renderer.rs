//! A host-independent interface for renderers that deliver CPU-readable frames.
use crate::{Camera, Frame, PathTracer, Rasterizer, Scene, SceneError};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error(transparent)]
    Scene(#[from] SceneError),
    #[error("invalid camera")]
    Camera,
    #[error("expected {expected} RGBA bytes, received {actual}")]
    BufferSize { expected: usize, actual: usize },
    #[error(transparent)]
    Backend(Box<dyn std::error::Error + Send + Sync>),
}

/// An application can select a backend at runtime or implement its own.
/// Each successful render replaces every pixel, including background hits.
/// The caller owns the frame, so backend switches need no new allocation.
pub trait Renderer {
    fn render_frame(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        frame: &mut Frame,
    ) -> Result<(), RenderError>;
}

pub(crate) fn validate(scene: &Scene, camera: &Camera) -> Result<(), RenderError> {
    scene.validate()?;
    if !camera.is_valid() {
        return Err(RenderError::Camera);
    }
    Ok(())
}

impl Renderer for Rasterizer {
    fn render_frame(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        frame: &mut Frame,
    ) -> Result<(), RenderError> {
        validate(scene, camera)?;
        self.render(scene, camera, frame);
        Ok(())
    }
}

impl Renderer for PathTracer {
    fn render_frame(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        frame: &mut Frame,
    ) -> Result<(), RenderError> {
        validate(scene, camera)?;
        self.render(scene, camera, frame);
        Ok(())
    }
}

impl Frame {
    /// Import a color-only image from an external backend. Clears previous picks
    /// and decodes sRGB if linear output was requested. This cannot recover HDR.
    pub fn replace_rgba(&mut self, rgba: &[u8]) -> Result<(), RenderError> {
        if rgba.len() != self.rgba.len() {
            return Err(RenderError::BufferSize {
                expected: self.rgba.len(),
                actual: rgba.len(),
            });
        }
        self.rgba.copy_from_slice(rgba);
        self.ids.fill(0);
        self.faces.fill(0);
        self.depth.fill(f32::INFINITY);
        for (pixel, c) in self.linear.iter_mut().zip(rgba.as_chunks::<4>().0) {
            *pixel = crate::shading::srgb([c[0], c[1], c[2]]);
        }
        Ok(())
    }
}

/// Writable, fixed-size frame planes for third-party implementations of [Renderer].
/// Color uses sRGB RGBA8. The other planes have one element per pixel in row order.
/// Use ID zero and infinite depth for background pixels.
pub struct FramePlanes<'a> {
    pub rgba: &'a mut [u8],
    pub depth: &'a mut [f32],
    pub ids: &'a mut [u32],
    pub faces: &'a mut [u32],
    /// Scene-linear radiance before exposure and tone mapping, when requested.
    pub linear: Option<&'a mut [glam::Vec3]>,
}

impl Frame {
    /// Borrow the planes without reallocating them. Renderers must overwrite all
    /// active planes, including pixels that no longer hit a surface.
    pub fn planes_mut(&mut self) -> FramePlanes<'_> {
        FramePlanes {
            rgba: &mut self.rgba,
            depth: &mut self.depth,
            ids: &mut self.ids,
            faces: &mut self.faces,
            linear: (!self.linear.is_empty()).then_some(self.linear.as_mut_slice()),
        }
    }
}

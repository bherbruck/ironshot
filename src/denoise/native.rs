use super::{Oidn, guides};
use crate::{Camera, Frame, Scene};
use anyhow::{Context, Result};
use rayon::prelude::*;

impl Oidn {
    /// Filter scene-linear, straight RGB using the primary surface albedo
    /// and world normal. Render with [Frame::enable_linear] and supply the
    /// same camera and scene. For motion blur use the center of the shutter.
    /// This does not modify coverage, pick keys, depth or face labels.
    /// Failed renders leave the frame unchanged.
    pub fn spatial(&mut self, frame: &mut Frame, scene: &Scene, camera: &Camera) -> Result<()> {
        let color = frame
            .linear()
            .context("enable the frame's linear buffer before OIDN")?;
        let (albedo, normal) = guides(frame, scene, camera)?;
        let out = self.filter(
            frame.width(),
            frame.height(),
            color,
            Some((&albedo, &normal)),
        )?;
        // Preserve the original coverage, including transparent film and
        // partially exposed silhouettes.
        frame
            .linear
            .par_iter_mut()
            .zip(frame.rgba.par_chunks_exact_mut(4))
            .zip(out)
            .for_each(|((pixel, rgba), value)| {
                if rgba[3] != 0 {
                    *pixel = value;
                    rgba[..3].copy_from_slice(&scene.lighting.rgba(value)[..3]);
                }
            });
        Ok(())
    }
}

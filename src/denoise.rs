//! Guided filtering for noisy, scene-linear renders.
//!
//! Enable [Frame::enable_linear] **before** rendering. For independent stills
//! call [Denoiser::spatial]. For a continuous sequence use [Denoiser::temporal]
//! on freshly rendered frames in order, varying the path tracer seed. Reuse
//! mesh and texture allocations and instance IDs so moving parts can be
//! identified. Replacing a mesh (including a freshly deformed skin) or
//! material drops history on that part. Lighting or viewport size changes
//! invalidate the whole history. Changing display exposure is safe.
//! Use [Denoiser::set_samples] when the render budget is known. This helps
//! the filter distinguish Monte Carlo noise from details on a single part.
//!
//! ```
//! use ironshot::{Camera, Frame, PathTracer, Scene, denoise::Denoiser};
//! let scene = Scene::default();
//! let camera = Camera::default();
//! let mut frame = Frame::new(64, 64)?;
//! frame.enable_linear();
//! let mut filter = Denoiser::default();
//! for seed in 0..4 {
//!     PathTracer { samples: 1, seed, ..Default::default() }
//!         .render(&scene, &camera, &mut frame);
//!     filter.temporal(&mut frame, &scene, &camera)?;
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
mod guides;
#[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
mod native;
#[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
mod oidn;
#[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
pub use {
    guides::guides,
    oidn::{Oidn, OidnDevice},
};

mod spatial;
mod temporal;
#[cfg(test)]
mod tests;

use crate::{Camera, Frame, Scene, SceneError};
use glam::Vec3;
use rayon::prelude::*;
use spatial::Guide;
use temporal::History;

#[derive(Debug, thiserror::Error)]
pub enum DenoiseError {
    #[error("enable the frame's linear buffer before rendering")]
    MissingLinear,
    #[error("invalid camera for depth reconstruction")]
    Camera,
    #[error(transparent)]
    Scene(#[from] SceneError),
    #[error("invalid linear radiance or surface depth at pixel {0}")]
    InvalidPixel(usize),
}

/// Reusable CPU filter. Depth, picking IDs and face labels are read-only.
/// Both filtering methods replace linear RGB and regenerate display RGB.
/// Filter before compositing or drawing outlines. Alpha is preserved.
pub struct Denoiser {
    passes: u8,
    samples: u32,
    guides: Vec<Guide>,
    scratch: Vec<Vec3>,
    history: Option<History>,
}

impl Default for Denoiser {
    fn default() -> Self {
        Self::new(3)
    }
}

impl Denoiser {
    /// Each successive à trous pass doubles the kernel spacing. At most
    /// five passes are used. Zero bypasses spatial filtering.
    pub fn new(passes: u8) -> Self {
        Self {
            passes: passes.min(5),
            samples: 0,
            guides: Vec::new(),
            scratch: Vec::new(),
            history: None,
        }
    }

    /// Set the camera samples per pixel in each new input frame. Use zero
    /// for an unknown budget. Up to four samples retain the original broad
    /// filter. Above that budget the range adapts to local RGB variance.
    ///
    /// The hint applies to both spatial and temporal filtering. It persists
    /// across [Self::reset] and does not change the temporal history weights.
    pub fn set_samples(&mut self, samples: u32) {
        self.samples = samples;
    }

    /// Drop accumulated radiance after a cut, seek or render setting change.
    pub fn reset(&mut self) {
        self.history = None;
    }

    /// Filter one image using only its own geometry and linear color.
    /// This also clears any temporal history.
    pub fn spatial(
        &mut self,
        frame: &mut Frame,
        scene: &Scene,
        camera: &Camera,
    ) -> Result<(), DenoiseError> {
        self.filter(frame, scene, camera, false)
    }

    /// Reproject visible rigid parts to the previous view, reject occlusions,
    /// accumulate and then spatially filter. Static shots use a running
    /// average, then exponential smoothing with a gain of 1/32. Moving shots
    /// clamp to the current neighborhood and use a minimum gain of 1/8.
    /// Previous spatial blur never feeds back.
    ///
    /// Use the camera and transforms at the center of the shutter interval.
    /// Center-ray guides approximate motion-blurred and defocused surfaces.
    pub fn temporal(
        &mut self,
        frame: &mut Frame,
        scene: &Scene,
        camera: &Camera,
    ) -> Result<(), DenoiseError> {
        self.filter(frame, scene, camera, true)
    }

    fn filter(
        &mut self,
        frame: &mut Frame,
        scene: &Scene,
        camera: &Camera,
        temporal: bool,
    ) -> Result<(), DenoiseError> {
        if frame.linear.is_empty() {
            return Err(DenoiseError::MissingLinear);
        }
        if !camera.is_valid() {
            return Err(DenoiseError::Camera);
        }
        scene.validate()?;
        if let Some(i) = frame
            .linear
            .par_iter()
            .enumerate()
            .find_map_first(|(i, c)| {
                (!c.is_finite() || (frame.ids[i] != 0 && !(0.0..=1.0).contains(&frame.depth[i])))
                    .then_some(i)
            })
        {
            return Err(DenoiseError::InvalidPixel(i));
        }

        self.guides.resize(frame.ids.len(), Guide::default());
        self.scratch.resize(frame.ids.len(), Vec3::ZERO);
        spatial::guides(frame, camera, scene, &mut self.guides);
        if temporal {
            let history = self.history.get_or_insert_with(History::default);
            history.accumulate(frame, scene, camera, &self.guides, &mut self.scratch);
        } else {
            self.reset();
        }
        if self.passes > 0 {
            spatial::ranges(frame, &mut self.guides, self.samples);
        }
        for pass in 0..self.passes {
            spatial::filter(frame, &self.guides, &mut self.scratch, pass);
        }
        frame
            .rgba
            .par_chunks_exact_mut(4)
            .zip(frame.linear.par_iter())
            .for_each(|(rgba, &color)| {
                rgba[..3].copy_from_slice(&scene.lighting.rgba(color)[..3]);
            });
        Ok(())
    }
}

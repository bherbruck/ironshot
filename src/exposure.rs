//! Spatial antialiasing and shutter integration in linear RGB.
use crate::{Frame, Lighting, SizeError};
use glam::Vec3;
use rayon::prelude::*;

/// Retains scratch memory between exposures. The output's picking buffers
/// come from the sample closest to the shutter center, before color averaging.
pub struct Exposure {
    scratch: Frame,
    sums: Vec<Vec3>,
    scale: usize,
}

impl Exposure {
    /// Use the output dimensions and the number of samples per axis.
    /// Each scratch dimension must fit in a single Frame.
    pub fn new(output: &Frame, scale: u32) -> Result<Self, SizeError> {
        let mut scratch = Frame::new(
            output.width().saturating_mul(scale),
            output.height().saturating_mul(scale),
        )?;
        scratch.enable_linear();
        Ok(Self {
            scratch,
            sums: vec![Vec3::ZERO; output.ids.len()],
            scale: scale as usize,
        })
    }

    /// Render a normalized, positive-weight sequence from [crate::animation::Shutter].
    /// The callback must overwrite the supplied frame with a render pass.
    /// Panics if output dimensions have changed or the sample list is empty.
    pub fn render<T>(
        &mut self,
        output: &mut Frame,
        lighting: &Lighting,
        samples: impl ExactSizeIterator<Item = (T, f32)>,
        mut draw: impl FnMut(T, &mut Frame),
    ) {
        let Self {
            scratch,
            sums,
            scale,
        } = self;
        let s = *scale;
        assert_eq!(
            (output.width * s, output.height * s),
            (scratch.width, scratch.height)
        );
        assert_ne!(samples.len(), 0);
        let center = samples.len() / 2;
        sums.fill(Vec3::ZERO);
        for (k, (time, weight)) in samples.enumerate() {
            draw(time, scratch);
            let width = output.width;
            let gain = weight / (s * s) as f32;
            sums.par_iter_mut()
                .zip(output.ids.par_iter_mut())
                .zip(output.depth.par_iter_mut())
                .zip(output.faces.par_iter_mut())
                .enumerate()
                .for_each(|(i, (((sum, id), depth), face))| {
                    let first = (i / width * scratch.width + i % width) * s;
                    let mut rgb = Vec3::ZERO;
                    for y in 0..s {
                        let start = first + y * scratch.width;
                        rgb += scratch.linear[start..start + s]
                            .iter()
                            .copied()
                            .sum::<Vec3>();
                    }
                    *sum += rgb * gain;
                    if k == center {
                        let mid = first + s / 2 * (scratch.width + 1);
                        *id = scratch.ids[mid];
                        *face = scratch.faces[mid];
                        *depth = scratch.depth[mid];
                    }
                });
        }
        if !output.linear.is_empty() {
            output.linear.copy_from_slice(sums)
        }
        output
            .rgba
            .par_chunks_exact_mut(4)
            .zip(sums.par_iter())
            .for_each(|(rgba, &rgb)| rgba.copy_from_slice(&lighting.rgba(rgb)));
    }
}

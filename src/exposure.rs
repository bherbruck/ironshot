//! Spatial antialiasing and shutter integration in linear RGB.
use crate::{Frame, Lighting, SizeError};
use glam::Vec3;
use rayon::prelude::*;

/// Retains scratch memory between exposures. The output's picking buffers
/// come from the sample closest to the shutter center, before color averaging.
pub struct Exposure {
    scratch: Frame,
    sums: Vec<Vec3>,
    coverage: Vec<f32>,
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
            coverage: vec![0.; output.ids.len()],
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
        let Ok(()) = self.try_render(output, lighting, samples, |time, frame| {
            draw(time, frame);
            Ok::<(), std::convert::Infallible>(())
        });
    }

    /// Like [Self::render], but stop at the first failed sample and return
    /// its error. Discard the output on failure, since its picking buffers
    /// may already contain the center sample. The exposure can be reused.
    pub fn try_render<T, E>(
        &mut self,
        output: &mut Frame,
        lighting: &Lighting,
        samples: impl ExactSizeIterator<Item = (T, f32)>,
        mut draw: impl FnMut(T, &mut Frame) -> Result<(), E>,
    ) -> Result<(), E> {
        let Self {
            scratch,
            sums,
            coverage,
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
        coverage.fill(0.);
        for (k, (time, weight)) in samples.enumerate() {
            draw(time, scratch)?;
            let width = output.width;
            let gain = weight / (s * s) as f32;
            sums.par_iter_mut()
                .zip(coverage.par_iter_mut())
                .zip(output.ids.par_iter_mut())
                .zip(output.depth.par_iter_mut())
                .zip(output.faces.par_iter_mut())
                .enumerate()
                .for_each(|(i, ((((sum, alpha), id), depth), face))| {
                    let first = (i / width * scratch.width + i % width) * s;
                    let mut rgb = Vec3::ZERO;
                    for y in 0..s {
                        let start = first + y * scratch.width;
                        for j in start..start + s {
                            let a = f32::from(scratch.rgba[j * 4 + 3]) / 255.;
                            *alpha += a * gain;
                            rgb += scratch.linear[j] * a;
                        }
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
        // Accumulate associated color, then unassociate before tone mapping.
        for (rgb, &a) in sums.iter_mut().zip(coverage.iter()) {
            if a > 0. && (a - 1.).abs() > 1e-5 {
                *rgb /= a;
            }
        }
        if !output.linear.is_empty() {
            output.linear.copy_from_slice(sums)
        }
        output
            .rgba
            .par_chunks_exact_mut(4)
            .zip(sums.par_iter())
            .zip(coverage.par_iter())
            .for_each(|((rgba, &rgb), &a)| {
                rgba.copy_from_slice(&lighting.rgba(rgb));
                rgba[3] = (a * 255.).round() as u8;
            });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_sample_stops_the_exposure() {
        let mut output = Frame::new(8, 8).unwrap();
        let mut exposure = Exposure::new(&output, 1).unwrap();
        let samples = [(0, 0.25), (1, 0.5), (2, 0.25)];
        let mut drawn = Vec::new();
        let result = exposure.try_render(
            &mut output,
            &Lighting::default(),
            samples.into_iter(),
            |time, frame| {
                drawn.push(time);
                if time == 1 {
                    return Err("sample failed");
                }
                frame.linear.fill(Vec3::ONE);
                Ok(())
            },
        );
        assert_eq!(result, Err("sample failed"));
        assert_eq!(drawn, [0, 1]);
    }
}

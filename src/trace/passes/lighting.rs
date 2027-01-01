//! Additive scene-linear contributions from the same samples as beauty.
use super::Error;
use crate::{
    Camera, Frame,
    trace::{AdaptiveSampling, PreparedScene},
};
use glam::Vec3;
use rayon::prelude::*;
use std::ops::Index;

#[cfg(test)]
mod tests;

/// A color-weighted radiance pass. Add all ten to reconstruct beauty.
/// Direct terms include light reached immediately after the first camera
/// interaction. A further interaction contributes to an indirect term.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightPass {
    DiffuseDirect,
    DiffuseIndirect,
    GlossyDirect,
    GlossyIndirect,
    TransmissionDirect,
    TransmissionIndirect,
    VolumeDirect,
    VolumeIndirect,
    Emission,
    Environment,
}

impl LightPass {
    pub const ALL: [Self; 10] = [
        Self::DiffuseDirect,
        Self::DiffuseIndirect,
        Self::GlossyDirect,
        Self::GlossyIndirect,
        Self::TransmissionDirect,
        Self::TransmissionIndirect,
        Self::VolumeDirect,
        Self::VolumeIndirect,
        Self::Emission,
        Self::Environment,
    ];

    /// Layer name between the EXR view name and the channel suffix.
    pub const fn name(self) -> &'static str {
        match self {
            Self::DiffuseDirect => "DiffDir",
            Self::DiffuseIndirect => "DiffInd",
            Self::GlossyDirect => "GlossDir",
            Self::GlossyIndirect => "GlossInd",
            Self::TransmissionDirect => "TransDir",
            Self::TransmissionIndirect => "TransInd",
            Self::VolumeDirect => "VolumeDir",
            Self::VolumeIndirect => "VolumeInd",
            Self::Emission => "Emit",
            Self::Environment => "Env",
        }
    }
}

/// Unassociated linear RGB contributions for a pixel. Index with [LightPass].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LightSample([Vec3; LightPass::ALL.len()]);

impl Index<LightPass> for LightSample {
    type Output = Vec3;

    fn index(&self, pass: LightPass) -> &Self::Output {
        &self.0[pass as usize]
    }
}

impl LightSample {
    /// Reconstruct pre-grade radiance up to floating-point summation error.
    pub fn beauty(&self) -> Vec3 {
        self.0.iter().sum()
    }

    pub(in crate::trace) fn scale(&mut self, scale: f32) {
        for value in &mut self.0 {
            *value *= scale;
        }
    }

    pub(in crate::trace) fn add(&mut self, other: &Self, scale: f32) {
        for (dst, src) in self.0.iter_mut().zip(&other.0) {
            *dst += *src * scale;
        }
    }

    pub(in crate::trace) fn take_channel(&mut self, other: &Self, channel: usize) {
        for (dst, src) in self.0.iter_mut().zip(&other.0) {
            dst[channel] = src[channel];
        }
    }
}

/// Lighting decomposition of a CPU render. The first pixel is top left.
pub struct LightPasses {
    size: [u32; 2],
    pixels: Vec<LightSample>,
    coverage: Vec<f32>,
}

impl LightPasses {
    /// Empty accumulator for shutter samples or spatial supersampling.
    pub fn new(size: [u32; 2]) -> Result<Self, Error> {
        let [w, h] = size;
        if w == 0 || h == 0 || w > 8192 || h > 8192 || w * h > 16_777_216 {
            return Err(Error::Size);
        }
        let mut pixels = Vec::new();
        let count = (w * h) as usize;
        pixels.try_reserve_exact(count).map_err(|_| Error::Size)?;
        pixels.resize(count, LightSample::default());
        Ok(Self {
            size,
            pixels,
            coverage: Vec::new(),
        })
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn pixels(&self) -> &[LightSample] {
        &self.pixels
    }

    /// Blend one shutter tap, optionally downsampling a supersampled render.
    /// Apply any holdout to `frame` first. Accumulation weights by source
    /// alpha before averaging, then stores straight RGB for the EXR writer.
    /// Start with [Self::new] and use the same weights as [crate::Exposure].
    pub fn accumulate(&mut self, source: &Self, frame: &Frame, weight: f32) -> Result<(), Error> {
        if !weight.is_finite() || weight < 0.0 {
            return Err(Error::Invalid);
        }
        let width = self.size[0] as usize;
        let scale = frame.width / width;
        if source.size != [frame.width(), frame.height()]
            || width * scale != frame.width
            || self.size[1] as usize * scale != frame.height
        {
            return Err(Error::Mismatch);
        }
        if weight == 0.0 {
            return Ok(());
        }
        self.coverage.resize(self.pixels.len(), 0.0);
        let gain = weight / (scale * scale) as f32;
        self.pixels
            .par_iter_mut()
            .zip(&mut self.coverage)
            .enumerate()
            .for_each(|(i, (dst, coverage))| {
                let first = (i / width * frame.width + i % width) * scale;
                dst.scale(*coverage);
                for y in 0..scale {
                    let row = first + y * frame.width;
                    for p in row..row + scale {
                        let a = f32::from(frame.rgba[4 * p + 3]) / 255.0 * gain;
                        dst.add(&source.pixels[p], a);
                        *coverage += a;
                    }
                }
                if *coverage > 0.0 {
                    dst.scale(coverage.recip());
                }
            });
        Ok(())
    }
}

impl PreparedScene<'_> {
    /// Render beauty and its additive lighting passes in one CPU integration.
    /// Enables the frame's linear plane and shares adaptive stopping decisions.
    pub fn render_lighting(
        &self,
        camera: &Camera,
        frame: &mut Frame,
        adaptive: Option<AdaptiveSampling>,
    ) -> Result<LightPasses, Error> {
        if !camera.is_valid() {
            return Err(Error::Invalid);
        }
        let mut layers = LightPasses::new([frame.width(), frame.height()])?;
        frame.enable_linear();
        self.integrate(
            camera,
            frame,
            0..self.settings.samples.max(1),
            adaptive,
            None,
            Some(&mut layers.pixels),
        );
        Ok(layers)
    }
}

/// The first interaction determines the family of subsequent light.
/// A mixed reflection carries a per-channel glossy fraction.
#[derive(Default)]
enum First {
    #[default]
    Volume,
    Transmission,
    Reflection(Vec3),
}

#[derive(Default)]
pub(in crate::trace) struct Recorder {
    pub sample: LightSample,
    first: First,
}

impl Recorder {
    pub fn transmission(&mut self) {
        self.first = First::Transmission;
    }

    pub fn reflection(&mut self, glossy: Vec3) {
        self.first = First::Reflection(glossy);
    }

    pub fn primary(&mut self, pass: LightPass, value: Vec3) {
        self.sample.0[pass as usize] += value;
    }

    pub fn split(&mut self, value: Vec3, glossy: Vec3, direct: bool) {
        use LightPass::*;
        let glossy = glossy.clamp(Vec3::ZERO, value.max(Vec3::ZERO));
        self.primary(if direct { GlossyDirect } else { GlossyIndirect }, glossy);
        self.primary(
            if direct {
                DiffuseDirect
            } else {
                DiffuseIndirect
            },
            value - glossy,
        );
    }

    pub fn deposit(&mut self, value: Vec3, direct: bool) {
        use LightPass::*;
        match self.first {
            First::Volume => {
                self.primary(if direct { VolumeDirect } else { VolumeIndirect }, value)
            }
            First::Transmission => self.primary(
                if direct {
                    TransmissionDirect
                } else {
                    TransmissionIndirect
                },
                value,
            ),
            First::Reflection(share) => self.split(value, share * value, direct),
        }
    }
}

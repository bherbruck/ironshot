//! Additive scene-linear contributions from the same samples as beauty.
use super::{Error, LightGroups, LightSource, groups::GroupRecord};
use crate::{
    Camera, Frame,
    trace::{AdaptiveSampling, PreparedScene},
};
use glam::Vec3;
use rayon::{iter::Either, prelude::*};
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

/// Lighting decomposition of a path-traced render. The first pixel is top left.
pub struct LightPasses {
    size: [u32; 2],
    pixels: Vec<LightSample>,
    coverage: Vec<f32>,
    config: Option<LightGroups>,
    groups: Vec<Vec3>,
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
            config: None,
            groups: Vec::new(),
        })
    }

    /// Empty grouped accumulator for shutter taps or spatial supersampling.
    pub fn new_grouped(size: [u32; 2], groups: &LightGroups) -> Result<Self, Error> {
        let mut passes = Self::new(size)?;
        let count = passes.pixels.len() * groups.names().len();
        passes
            .groups
            .try_reserve_exact(count)
            .map_err(|_| Error::Size)?;
        passes.groups.resize(count, Vec3::ZERO);
        passes.config = Some(groups.clone());
        Ok(passes)
    }

    /// Names in pixel order. Empty when grouping was not requested.
    pub fn group_names(&self) -> &[String] {
        self.config.as_ref().map_or(&[], LightGroups::names)
    }

    /// Straight scene-linear RGB per group at the given row-major pixel.
    /// Add these contributions to reconstruct beauty independently of the
    /// diffuse, glossy and other interaction passes.
    pub fn group_pixel(&self, index: usize) -> &[Vec3] {
        let width = self.group_names().len();
        let start = index * width;
        &self.groups[start..start + width]
    }

    /// Store one resolved pixel from the native GPU in LightPass::ALL order.
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    pub(crate) fn set_pixel(
        &mut self,
        index: usize,
        passes: [Vec3; LightPass::ALL.len()],
        groups: &[Vec3],
    ) {
        let width = self.group_names().len();
        let start = index * width;
        self.pixels[index] = LightSample(passes);
        self.groups[start..start + width].copy_from_slice(groups);
    }

    pub(in crate::trace) fn outputs(
        passes: Option<&mut Self>,
        size: usize,
    ) -> impl IndexedParallelIterator<Item = Option<PixelLayers<'_>>> {
        match passes {
            Some(p) => {
                Either::Left(samples_mut(&mut p.pixels, &mut p.groups, p.config.as_ref()).map(Some))
            }
            None => Either::Right((0..size).into_par_iter().map(|_| None)),
        }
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
        if self.config != source.config {
            return Err(Error::GroupMismatch);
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
        samples_mut(&mut self.pixels, &mut self.groups, self.config.as_ref())
            .zip(&mut self.coverage)
            .enumerate()
            .for_each(|(i, (mut dst, coverage))| {
                let first = (i / width * frame.width + i % width) * scale;
                dst.scale(*coverage);
                for y in 0..scale {
                    let row = first + y * frame.width;
                    for p in row..row + scale {
                        let a = f32::from(frame.rgba[4 * p + 3]) / 255.0 * gain;
                        dst.add(&source.pixels[p], source.group_pixel(p), a);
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

pub(in crate::trace) struct PixelLayers<'a> {
    sample: &'a mut LightSample,
    groups: &'a mut [Vec3],
    config: Option<&'a LightGroups>,
}

impl PixelLayers<'_> {
    pub fn scale(&mut self, factor: f32) {
        self.sample.scale(factor);
        for value in self.groups.iter_mut() {
            *value *= factor;
        }
    }

    fn add(&mut self, sample: &LightSample, groups: &[Vec3], scale: f32) {
        self.sample.add(sample, scale);
        for (dst, src) in self.groups.iter_mut().zip(groups) {
            *dst += *src * scale;
        }
    }
}

// Keep all group values for a pixel contiguous. Each worker owns its
// pixel, so neither shutter accumulation nor path recording needs atomics.
fn samples_mut<'a>(
    pixels: &'a mut [LightSample],
    values: &'a mut [Vec3],
    config: Option<&'a LightGroups>,
) -> impl IndexedParallelIterator<Item = PixelLayers<'a>> {
    let grouped = match config {
        Some(c) => Either::Left(values.par_chunks_exact_mut(c.names().len())),
        None => Either::Right(
            (0..pixels.len())
                .into_par_iter()
                .map(|_| &mut [] as &mut [Vec3]),
        ),
    };
    pixels
        .par_iter_mut()
        .zip(grouped)
        .map(move |(sample, groups)| PixelLayers {
            sample,
            groups,
            config,
        })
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
        self.render_layers(camera, frame, adaptive, None)
    }

    /// Render the normal lighting passes plus a second partition by light
    /// source. Every group shares the camera paths, visibility, scattering,
    /// MIS weights, adaptive sampling and caustic map used by beauty.
    pub fn render_grouped(
        &self,
        camera: &Camera,
        frame: &mut Frame,
        adaptive: Option<AdaptiveSampling>,
        groups: &LightGroups,
    ) -> Result<LightPasses, Error> {
        groups.validate(self.scene)?;
        self.render_layers(camera, frame, adaptive, Some(groups))
    }

    fn render_layers(
        &self,
        camera: &Camera,
        frame: &mut Frame,
        adaptive: Option<AdaptiveSampling>,
        groups: Option<&LightGroups>,
    ) -> Result<LightPasses, Error> {
        if !camera.is_valid() {
            return Err(Error::Invalid);
        }
        let size = [frame.width(), frame.height()];
        let mut layers = match groups {
            Some(config) => LightPasses::new_grouped(size, config)?,
            None => LightPasses::new(size)?,
        };
        frame.enable_linear();
        self.integrate(
            camera,
            frame,
            0..self.settings.samples.max(1),
            adaptive,
            None,
            Some(&mut layers),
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

pub(in crate::trace) struct Recorder<'a> {
    sample: LightSample,
    first: First,
    groups: Option<GroupRecord<'a>>,
}

impl<'a> Recorder<'a> {
    pub fn new(pixel: &PixelLayers<'a>) -> Self {
        Self {
            sample: LightSample::default(),
            first: First::default(),
            groups: pixel.config.map(GroupRecord::new),
        }
    }

    pub fn source(&mut self, source: LightSource, value: Vec3) {
        if let Some(groups) = &mut self.groups {
            groups.record(source, value);
        }
    }

    pub fn take_channel(&mut self, other: &Self, channel: usize) {
        self.sample.take_channel(&other.sample, channel);
        if let (Some(dst), Some(src)) = (&mut self.groups, &other.groups) {
            for (a, b) in dst.values_mut().iter_mut().zip(src.values()) {
                a[channel] = b[channel];
            }
        }
    }

    pub fn scale(&mut self, factor: f32) {
        self.sample.scale(factor);
        if let Some(groups) = &mut self.groups {
            for value in groups.values_mut() {
                *value *= factor;
            }
        }
    }

    pub fn commit(self, pixel: &mut PixelLayers<'_>) {
        let values = self.groups.as_ref().map_or(&[][..], GroupRecord::values);
        pixel.add(&self.sample, values, 1.0);
    }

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

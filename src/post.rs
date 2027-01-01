//! Scene-linear lens effects followed by a display LUT and deterministic grain.
//!
//! Call [Frame::enable_linear] before rendering. Grade after compositing, before
//! drawing overlays. Every invocation starts from the original scene radiance,
//! so scrubbing, regrading and distributing individual frames remain independent.
//!
//! ```
//! use ironshot::{Frame, Lighting, post::PostProcess};
//! let mut frame = Frame::new(64, 32)?;
//! frame.enable_linear();
//! // Render the scene into the frame here.
//! let grade = PostProcess { bloom: 0.06, vignette: 0.18, grain: 0.008, ..Default::default() };
//! grade.apply(&mut frame, &Lighting::default(), 42)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::{Frame, Lighting};
use glam::{DVec3, Vec3};
use rayon::prelude::*;
use std::{str::FromStr, sync::Arc};
use thiserror::Error;

/// Optional lens and print effects. All zeroes use the renderer's usual grade.
#[derive(Clone, Debug, Default)]
pub struct PostProcess {
    /// Fraction of highlight energy redistributed into the bloom halo (0..=1).
    pub bloom: f32,
    /// Fractional corner light loss with cosine-fourth falloff (0..=1).
    pub vignette: f32,
    /// Monochrome grain strength in sRGB units (0..=1, typically 0.005–0.03).
    pub grain: f32,
    /// Display-referred .cube transform applied to sRGB values before grain.
    pub lut: Option<Lut>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PostError {
    #[error("enable linear RGB before rendering a frame for post-processing")]
    MissingLinear,
    #[error("{0} must be finite and between zero and one")]
    Strength(&'static str),
    #[error("invalid exposure")]
    Exposure,
    #[error("AgX log contrast must be finite and between 0.25 and 4")]
    Contrast,
    #[error("non-finite scene radiance at pixel {0}")]
    Radiance(usize),
}

impl PostProcess {
    /// Replace display RGB, preserving alpha, scene-linear RGB and picking data.
    /// A new seed changes only the grain. Use the frame number modulo the loop
    /// length for a repeating sequence, or keep a fixed seed for stills.
    pub fn apply(
        &self,
        frame: &mut Frame,
        lighting: &Lighting,
        seed: u32,
    ) -> Result<(), PostError> {
        self.apply_with_contrast(frame, lighting, seed, 1.)
    }

    /// As [Self::apply], with Bloodshot's AgX log contrast control.
    /// A slope of one preserves the default grade. Clip ignores contrast.
    pub fn apply_with_contrast(
        &self,
        frame: &mut Frame,
        lighting: &Lighting,
        seed: u32,
        slope: f32,
    ) -> Result<(), PostError> {
        if !(0.25..=4.).contains(&slope) {
            return Err(PostError::Contrast);
        }
        for (name, value) in [
            ("bloom", self.bloom),
            ("vignette", self.vignette),
            ("grain", self.grain),
        ] {
            if !(0.0..=1.0).contains(&value) {
                return Err(PostError::Strength(name));
            }
        }
        let exposure = lighting.exposure.exp2();
        if !lighting.exposure.is_finite() || !exposure.is_finite() {
            return Err(PostError::Exposure);
        }
        let (w, h) = (frame.width, frame.height);
        let src = &frame.linear;
        if src.is_empty() {
            return Err(PostError::MissingLinear);
        }
        if let Some(i) = src.iter().position(|v| !v.is_finite()) {
            return Err(PostError::Radiance(i));
        }
        let bloom = (self.bloom > 0.0).then(|| Bloom::build(frame, exposure));
        // cos^4(theta) = (1 + k*r^2)^-2, calibrated at the sensor corners.
        let k = ((1.0 - self.vignette).max(1e-8).sqrt().recip() - 1.0) / (w * w + h * h) as f32;
        let grain_seed = hash(seed);
        frame
            .rgba
            .par_chunks_exact_mut(w * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let dy = (2 * y + 1) as f32 - h as f32;
                for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    if px[3] == 0 {
                        continue;
                    }
                    let i = y * w + x;
                    if slope == 1.
                        && bloom.is_none()
                        && k == 0.0
                        && self.grain == 0.0
                        && self.lut.is_none()
                    {
                        px[..3].copy_from_slice(&lighting.rgba(src[i])[..3]);
                        continue;
                    }
                    let mut linear = (src[i] * exposure).max(Vec3::ZERO);
                    if let Some(glow) = &bloom {
                        linear = linear.min(Vec3::splat(65504.0));
                        let scattered = bright(linear) * (f32::from(px[3]) / 255.0);
                        linear += (glow.upsample(x, y) - scattered) * self.bloom;
                    }
                    let dx = (2 * x + 1) as f32 - w as f32;
                    linear /= (1.0 + k * (dx * dx + dy * dy)).powi(2);
                    let mut rgb = lighting
                        .tone_map
                        .with_contrast(linear, slope)
                        .map(srgb_encode);
                    if let Some(lut) = &self.lut {
                        rgb = lut.sample(rgb).clamp(Vec3::ZERO, Vec3::ONE);
                    }
                    if self.grain > 0.0 {
                        let luma = rgb.dot(Vec3::new(0.2126, 0.7152, 0.0722));
                        let t = (5.0 * luma).clamp(0.0, 1.0);
                        let weight = (1.0 - luma * luma) * (0.4 + 0.6 * t * t * (3.0 - 2.0 * t));
                        rgb += Vec3::splat(
                            self.grain * weight * grain(x as u32, y as u32, grain_seed),
                        );
                    }
                    px[..3].copy_from_slice(&rgb.to_array().map(|c| (255.0 * c + 0.5) as u8));
                }
            });
        Ok(())
    }
}

fn srgb_encode(x: f32) -> f32 {
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

// Bloodshot cinema.metal.inc: combine a fine triangular distribution with
// overlapping 2×2 clumps from an independent stream, with no pixel-grid seams.
fn hash(mut x: u32) -> u32 {
    x = (x ^ (x >> 16)).wrapping_mul(0x7feb352d);
    x = (x ^ (x >> 15)).wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}

fn grain(x: u32, y: u32, seed: u32) -> f32 {
    let random = |x: u32, y: u32, s: u32| {
        (hash(x.wrapping_add(hash(y.wrapping_add(s)))) >> 8) as f32 / 16777216.0
    };
    let fine = random(x, y, seed) + random(x, y, seed ^ 0x9e3779b9) - 1.0;
    let s = seed ^ 0x85ebca6b;
    let clump =
        random(x, y, s) + random(x + 1, y, s) + random(x, y + 1, s) + random(x + 1, y + 1, s);
    0.75 * fine + 1.05 * (0.5 * clump - 1.0)
}

// Soft knee around unit exposed radiance, preserving the hue of bright ink.
fn bright(rgb: Vec3) -> Vec3 {
    let peak = rgb.max_element();
    let soft = 0.5 * (peak - 0.5).clamp(0.0, 1.0).powi(2);
    rgb * (soft.max(peak - 1.0) / peak.max(1e-6))
}

/// A half-resolution scattering field. No full-size temporary image is needed.
struct Bloom {
    w: usize,
    h: usize,
    pixels: Vec<Vec3>,
}

impl Bloom {
    fn build(frame: &Frame, exposure: f32) -> Self {
        let (w, h) = (frame.width, frame.height);
        let source = |x: usize, y: usize| {
            let i = y * w + x;
            let alpha = f32::from(frame.rgba[4 * i + 3]) / 255.0;
            let rgb = (frame.linear[i] * exposure).clamp(Vec3::ZERO, Vec3::splat(65504.0));
            bright(rgb) * alpha
        };
        let level = Self::reduce(w, h, source);
        // The nominal core spans 24 pixels on a 1080-line gate. Mixing
        // neighboring octave scales avoids a jump when the viewport resizes.
        let radius = (h as f32 / 45.0).max(2.0);
        level.combine(2.0, radius).0
    }

    fn reduce(w: usize, h: usize, input: impl Fn(usize, usize) -> Vec3 + Sync) -> Self {
        let (out_w, out_h) = (w.div_ceil(2), h.div_ceil(2));
        let mut pixels = vec![Vec3::ZERO; out_w * out_h];
        pixels
            .par_chunks_exact_mut(out_w)
            .enumerate()
            .for_each(|(y, row)| {
                // A separable binomial kernel centered between texels keeps
                // small moving highlights from jumping between coarse cells.
                let taps = |i: usize, n: usize| {
                    let i = 2 * i;
                    [
                        i.saturating_sub(1),
                        i,
                        (i + 1).min(n - 1),
                        (i + 2).min(n - 1),
                    ]
                };
                let filter = |[a, b, c, d]: [Vec3; 4]| ((a + d) + 3.0 * (b + c)) * 0.125;
                let ys = taps(y, h);
                for (x, pixel) in row.iter_mut().enumerate() {
                    let xs = taps(x, w);
                    *pixel = filter(ys.map(|j| filter(xs.map(|i| input(i, j)))));
                }
            });
        Self {
            w: out_w,
            h: out_h,
            pixels,
        }
    }

    // Normalize all scales together. The DC response is one, so a uniformly
    // bright field is unchanged by redistribution, including at the edges.
    fn combine(mut self, scale: f32, radius: f32) -> (Self, f32) {
        let weight =
            (scale / radius).min(radius / scale) * (2.0 - scale / (2.0 * radius)).clamp(0.0, 1.0);
        if scale >= radius * 2.0 || (self.w == 1 && self.h == 1) {
            return (self, weight);
        }
        let next = Self::reduce(self.w, self.h, |x, y| self.pixels[y * self.w + x]);
        let (coarse, tail) = next.combine(2.0 * scale, radius);
        let total = weight + tail;
        self.pixels
            .par_chunks_exact_mut(self.w)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, v) in row.iter_mut().enumerate() {
                    *v = v.lerp(coarse.upsample(x, y), tail / total);
                }
            });
        (self, total)
    }

    #[inline]
    fn upsample(&self, x: usize, y: usize) -> Vec3 {
        // Pixel-center alignment places the two children at ±1/4 texel.
        let taps = |i: usize, n: usize| {
            let center = i / 2;
            let other = if i.is_multiple_of(2) {
                center.saturating_sub(1)
            } else {
                (center + 1).min(n - 1)
            };
            (center, other)
        };
        let (x0, x1) = taps(x, self.w);
        let (y0, y1) = taps(y, self.h);
        let row = |j: usize| self.pixels[j * self.w + x0].lerp(self.pixels[j * self.w + x1], 0.25);
        row(y0).lerp(row(y1), 0.25)
    }
}

/// Validation failure in an Adobe .cube file. Physical line numbers start at one.
#[derive(Debug, Error, PartialEq, Eq)]
#[error(".cube line {line}: {message}")]
pub struct LutError {
    pub line: usize,
    pub message: &'static str,
}

/// Immutable color transform. Three-dimensional samples are stored red-fastest.
/// Input coordinates clamp to the declared domain, but outputs may be HDR.
#[derive(Clone, Debug)]
pub struct Lut {
    title: Option<String>,
    size: usize,
    is_3d: bool,
    low: DVec3,
    scale: DVec3,
    data: Arc<[Vec3]>,
}

impl Lut {
    /// Read one 1D or 3D table, following Bloodshot's core/color/cube.blood.
    /// Accepts DOMAIN_MIN/MAX or a shared LUT_3D_INPUT_RANGE.
    pub fn parse(source: &str) -> Result<Self, LutError> {
        let source = source.trim_start_matches('\u{feff}');
        let normalized;
        let source = if source.contains('\r') {
            normalized = source.replace("\r\n", "\n").replace('\r', "\n");
            &normalized
        } else {
            source
        };
        let mut title = None;
        let mut size = 0;
        let mut is_3d = false;
        let mut expected = 0;
        let mut domain_line = 1;
        let (mut low, mut high) = (None, None);
        let mut data = Vec::new();
        let mut count = 0;
        for (i, raw) in source.lines().enumerate() {
            count = i + 1;
            let error = |message| LutError {
                line: count,
                message,
            };
            let clean = raw.split('#').next().unwrap_or_default().trim();
            let mut parts = clean.split_ascii_whitespace();
            let Some(key) = parts.next() else { continue };
            if key.starts_with(|c: char| c.is_ascii_alphabetic()) && !data.is_empty() {
                return Err(error("unexpected header after samples"));
            }
            match key {
                "TITLE" => {
                    if title.is_some() {
                        return Err(error("duplicate TITLE"));
                    }
                    let quoted = raw.trim_start()["TITLE".len()..].trim_start();
                    let Some((name, rest)) =
                        quoted.strip_prefix('"').and_then(|s| s.split_once('"'))
                    else {
                        return Err(error("expected a quoted TITLE"));
                    };
                    if name.contains('\0')
                        || !(rest.trim().is_empty() || rest.trim_start().starts_with('#'))
                    {
                        return Err(error("invalid TITLE"));
                    }
                    title = Some(name.to_owned());
                }
                "LUT_3D_SIZE" | "LUT_1D_SIZE" => {
                    if size != 0 {
                        return Err(error("duplicate LUT size"));
                    }
                    is_3d = key == "LUT_3D_SIZE";
                    let limit = if is_3d { 256 } else { 65536 };
                    size = parts
                        .next()
                        .and_then(|n| n.parse::<usize>().ok())
                        .filter(|n| (2..=limit).contains(n) && parts.next().is_none())
                        .ok_or_else(|| error("invalid LUT size"))?;
                    expected = if is_3d { size * size * size } else { size };
                    data.reserve(expected.min(source.len() / 6));
                }
                "DOMAIN_MIN" | "DOMAIN_MAX" => {
                    let slot = if key == "DOMAIN_MIN" {
                        &mut low
                    } else {
                        &mut high
                    };
                    if slot.is_some() {
                        return Err(error("duplicate domain bound"));
                    }
                    *slot = Some(Vec3::from_array(numbers(parts, count)?));
                    domain_line = count;
                }
                "LUT_3D_INPUT_RANGE" => {
                    if low.is_some() || high.is_some() {
                        return Err(error("duplicate input range"));
                    }
                    let [lo, hi] = numbers(parts, count)?;
                    low = Some(Vec3::splat(lo));
                    high = Some(Vec3::splat(hi));
                    domain_line = count;
                }
                _ => {
                    if key.parse::<f32>().is_err() {
                        return Err(error("unrecognized header or sample"));
                    }
                    if expected == 0 {
                        return Err(error("missing LUT size before samples"));
                    }
                    if data.len() >= expected {
                        return Err(error("too many samples"));
                    }
                    data.push(Vec3::from_array(numbers(
                        clean.split_ascii_whitespace(),
                        count,
                    )?));
                }
            }
        }
        let low = low.unwrap_or(Vec3::ZERO).as_dvec3();
        let high = high.unwrap_or(Vec3::ONE).as_dvec3();
        if !low.cmplt(high).all() {
            return Err(LutError {
                line: domain_line,
                message: "domain maximum must exceed minimum",
            });
        }
        if size == 0 || data.len() != expected {
            return Err(LutError {
                line: count + 1,
                message: if size == 0 {
                    "missing LUT size"
                } else {
                    "too few samples"
                },
            });
        }
        let scale = (size - 1) as f64 / (high - low);
        Ok(Self {
            title,
            size,
            is_3d,
            low,
            scale,
            data: data.into(),
        })
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }
    pub fn size(&self) -> usize {
        self.size
    }
    pub fn is_3d(&self) -> bool {
        self.is_3d
    }

    /// Whether the table fits Bloodshot v1's clip LUT limits. This scans
    /// the samples, so check once when loading a project.
    pub fn valid_project_cube(&self) -> bool {
        let span = DVec3::splat((self.size - 1) as f64) / self.scale;
        self.is_3d
            && self.size <= 65
            && span.min_element() >= 1e-7
            && self.low.abs().max_element() <= 65504.
            && (self.low + span).abs().max_element() <= 65504.
            && self.data.iter().all(|v| v.abs().max_element() <= 65504.)
    }

    /// Per-channel linear interpolation for a curve, tetrahedral interpolation
    /// for a 3D cube. NaN coordinates select the lowest domain value.
    pub fn sample(&self, color: Vec3) -> Vec3 {
        let n = self.size;
        let coord = ((color.as_dvec3() - self.low) * self.scale)
            .clamp(DVec3::ZERO, DVec3::splat((n - 1) as f64));
        let [r, g, b] = coord.to_array().map(|c| (c as usize).min(n - 2));
        let t = coord - DVec3::new(r as f64, g as f64, b as f64);
        if !self.is_3d {
            let blend = |i: usize, j: usize| {
                (self.data[i]
                    .as_dvec3()
                    .lerp(self.data[i + 1].as_dvec3(), t[j]))[j] as f32
            };
            return Vec3::new(blend(r, 0), blend(g, 1), blend(b, 2));
        }
        // Visit the four vertices from 000 to 111 in descending fraction order.
        let mut axes = [(t.x, 1), (t.y, n), (t.z, n * n)];
        axes.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let [(hi, i), (mid, j), (lo, k)] = axes;
        let base = r + n * (g + n * b);
        let at = |offset: usize| self.data[base + offset].as_dvec3();
        (at(0) * (1.0 - hi) + at(i) * (hi - mid) + at(i + j) * (mid - lo) + at(i + j + k) * lo)
            .as_vec3()
    }
}

impl FromStr for Lut {
    type Err = LutError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

fn numbers<'a, const N: usize>(
    mut words: impl Iterator<Item = &'a str>,
    line: usize,
) -> Result<[f32; N], LutError> {
    let mut values = [0.0; N];
    for value in &mut values {
        *value = words
            .next()
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|x| x.is_finite())
            .ok_or(LutError {
                line,
                message: "missing or non-finite numeric value",
            })?;
    }
    if words.next().is_some() {
        return Err(LutError {
            line,
            message: "too many numeric values",
        });
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToneMap;

    fn clip() -> Lighting {
        Lighting {
            tone_map: ToneMap::Clip,
            ..Default::default()
        }
    }

    fn plate(w: u32, h: u32, color: Vec3) -> Frame {
        let mut frame = Frame::new(w, h).unwrap();
        frame.enable_linear();
        frame.linear.fill(color);
        frame.rgba.fill(255);
        frame
    }

    #[test]
    fn all_lens_effects_leave_geometry_radiance_and_mattes_unchanged() {
        let mut f = plate(35, 17, Vec3::splat(0.3));
        f.ids[0] = 7;
        f.faces[0] = 901;
        f.depth[0] = 0.8;
        f.rgba[3] = 88;
        f.rgba[4..8].fill(0);
        f.linear[0] = Vec3::new(15.0, 0.8, 0.5);
        let saved = f.clone();
        let grade = PostProcess {
            bloom: 0.36,
            vignette: 0.2,
            grain: 0.04,
            lut: None,
        };
        grade.apply(&mut f, &clip(), u32::MAX).unwrap();
        assert_eq!(f.linear, saved.linear);
        assert_eq!(f.depth, saved.depth);
        assert_eq!(f.ids, saved.ids);
        assert_eq!(f.faces, saved.faces);
        assert_eq!(f.rgba[3], 88);
        assert_eq!(&f.rgba[4..8], &[0; 4]);
        let result = f.rgba.clone();
        grade.apply(&mut f, &clip(), 40).unwrap();
        assert_ne!(f.rgba, result);
        grade.apply(&mut f, &clip(), u32::MAX).unwrap();
        assert_eq!(f.rgba, result);
    }

    #[test]
    fn bloom_preserves_uniform_fields_and_spreads_saturated_highlights() {
        let grade = PostProcess {
            bloom: 0.5,
            ..Default::default()
        };
        for (w, h) in [(1, 1), (1, 31), (28, 1), (121, 73)] {
            let color = Vec3::new(1.2, 0.4, 0.0);
            let mut f = plate(w, h, color);
            grade.apply(&mut f, &clip(), 0).unwrap();
            assert!(
                f.rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|c| *c == clip().rgba(color))
            );
        }
        let mut f = plate(64, 64, Vec3::ZERO);
        f.linear[32 * 64 + 32] = Vec3::X * 32.0;
        grade.apply(&mut f, &clip(), 0).unwrap();
        let i = 4 * (32 * 64 + 34);
        assert!(f.rgba[i] > 0);
        assert_eq!(&f.rgba[i + 1..i + 4], &[0, 0, 255]);
        f.rgba[(32 * 64 + 32) * 4 + 3] = 0;
        grade.apply(&mut f, &clip(), 0).unwrap();
        assert_eq!(f.rgba[i], 0);
    }

    #[test]
    fn vignette_is_radial_with_an_unchanged_center() {
        let grade = PostProcess {
            vignette: 0.75,
            ..Default::default()
        };
        let mut f = plate(9, 5, Vec3::splat(0.25));
        grade.apply(&mut f, &clip(), 0).unwrap();
        let v = |x: usize, y: usize| f.rgba[4 * (y * 9 + x)];
        assert_eq!(v(4, 2), 137);
        assert!(v(0, 0) < v(2, 2));
        assert_eq!(v(6, 2), v(4, 0));
        assert_eq!(v(0, 0), v(8, 4));
    }

    #[test]
    fn invalid_input_fails_before_writing() {
        let grade = PostProcess::default();
        let mut f = Frame::new(4, 1).unwrap();
        assert_eq!(
            grade.apply(&mut f, &clip(), 0),
            Err(PostError::MissingLinear)
        );
        f.enable_linear();
        f.linear[3] = Vec3::splat(f32::NAN);
        assert_eq!(grade.apply(&mut f, &clip(), 0), Err(PostError::Radiance(3)));
        let invalid = PostProcess {
            grain: -0.1,
            ..grade
        };
        assert_eq!(
            invalid.apply(&mut f, &clip(), 0),
            Err(PostError::Strength("grain"))
        );
        assert_eq!(f.rgba, [0; 16]);
    }

    #[test]
    fn cube_curves_accept_bom_comments_and_independent_domains() {
        let lut=Lut::parse("\u{feff}TITLE \"Stock #2\" # label\rDOMAIN_MIN -1 0 -2\r\nLUT_1D_SIZE 2\nDOMAIN_MAX 1 4 2\n0 0 0\n1 1 1 # high").unwrap();
        assert_eq!(lut.title(), Some("Stock #2"));
        assert!(!lut.is_3d());
        let v = lut.sample(Vec3::new(0.0, 1.0, 20.0));
        assert_eq!(v, Vec3::new(0.5, 0.25, 1.0));
        assert_eq!(lut.sample(Vec3::splat(f32::NAN)), Vec3::ZERO);
    }

    #[test]
    fn cube_uses_red_fastest_and_tetrahedral_weights() {
        let rows = "0 0 0\n0 0 0\n0 0 0\n1 0 0\n0 0 0\n0 0 1\n0 1 0\n1 1 1";
        let lut = Lut::parse(&format!("LUT_3D_SIZE 2\nLUT_3D_INPUT_RANGE 0 1\n{rows}")).unwrap();
        for [r, g, b] in [
            [0.2, 0.6, 0.9],
            [0.9, 0.6, 0.2],
            [0.2, 0.9, 0.6],
            [0.9, 0.2, 0.6],
            [0.6, 0.2, 0.9],
            [0.6, 0.9, 0.2],
        ] {
            let out = lut.sample(Vec3::new(r, g, b));
            assert!(out.abs_diff_eq(Vec3::new(r.min(g), g.min(b), r.min(b)), 1e-6));
        }
        assert_eq!(lut.sample(Vec3::ONE), Vec3::ONE);
    }

    #[test]
    fn grade_applies_the_cube_after_encoding() {
        let lut = Lut::parse("LUT_1D_SIZE 2\n1 1 1\n0 0 0").unwrap();
        let grade = PostProcess {
            lut: Some(lut),
            ..Default::default()
        };
        let mut f = plate(1, 1, Vec3::new(0.0, 0.25, 1.0));
        grade.apply(&mut f, &clip(), 0).unwrap();
        assert_eq!(f.rgba, [255, 118, 0, 255]);
    }

    #[test]
    fn malformed_tables_report_physical_lines() {
        for (text, line) in [
            ("# bad\nLUT_3D_SIZE 257", 2),
            ("LUT_3D_SIZE 2\r\n0 0 0\r\n", 3),
            ("LUT_1D_SIZE 2\n0 nan 0\n1 1 1", 2),
            ("LUT_1D_SIZE 2\n0 0 0\n1 1 1\n2 2 2", 4),
            ("LUT_3D_SIZE 2\nDOMAIN_MAX -1 1 1", 2),
            ("LUT_1D_SIZE 2\nLUT_3D_SIZE 2", 2),
        ] {
            assert_eq!(Lut::parse(text).unwrap_err().line, line);
        }
    }
}

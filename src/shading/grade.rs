//! Forward view transforms from Bloodshot's src/shading/grade/cinema_math.blood.
//! Matrices use the same column convention, evaluated here in single precision.

use glam::{Mat3, Vec3};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ToneMap {
    /// Bloodshot's polynomial AgX fit.
    #[default]
    AgX,
    /// AgX Base Rec.1886 with hue restoration and lower gamut protection.
    AgXOcio,
    /// Clamp to the display gamut without compressing highlights.
    Clip,
}

/// Decode a three-byte sRGB swatch to linear RGB.
pub fn srgb(rgb: [u8; 3]) -> Vec3 {
    Vec3::from_array(rgb.map(|byte| {
        let x = f32::from(byte) / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            crate::math::powf((x + 0.055) / 1.055, 2.4)
        }
    }))
}

#[inline]
fn encode(x: f32) -> f32 {
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * crate::math::powf(x, 1.0 / 2.4) - 0.055
    }
}

impl ToneMap {
    /// Scene-linear to display-linear RGB at unit log contrast.
    #[inline]
    pub fn apply(self, linear: Vec3) -> Vec3 {
        self.with_contrast(linear, 1.)
    }

    /// Slope about the AgX log-encoded middle gray, before the sigmoid.
    /// Clip has no logarithmic encoding and ignores this control.
    pub(crate) fn with_contrast(self, linear: Vec3, slope: f32) -> Vec3 {
        let rgb = linear.clamp(Vec3::ZERO, Vec3::splat(f32::MAX));
        match self {
            Self::Clip => rgb.min(Vec3::ONE),
            Self::AgX => agx(rgb, slope).powf(2.2),
            Self::AgXOcio => ocio(rgb, slope),
        }
    }

    #[inline]
    pub(super) fn rgba(self, linear: Vec3) -> [u8; 4] {
        let encoded = match self {
            // Combine the AgX gamma and the sRGB transfer's power segment.
            Self::AgX => agx(linear.clamp(Vec3::ZERO, Vec3::splat(f32::MAX)), 1.).map(|x| {
                if x <= 0.0031308_f32.powf(1.0 / 2.2) {
                    12.92 * crate::math::powf(x, 2.2)
                } else {
                    1.055 * crate::math::powf(x, 2.2 / 2.4) - 0.055
                }
            }),
            _ => self.apply(linear).map(encode),
        };
        let [r, g, b] = encoded
            .to_array()
            .map(|channel| (channel * 255.0 + 0.5) as u8);
        [r, g, b, 255]
    }
}

#[inline]
fn contrast(x: f32, slope: f32) -> f32 {
    const PIVOT: f32 = 10.0 / 16.5;
    if slope == 1. {
        x
    } else {
        (x - PIVOT) * slope + PIVOT
    }
}

fn agx(rgb: Vec3, slope: f32) -> Vec3 {
    const INSET: Mat3 = Mat3::from_cols(
        Vec3::new(0.84247906, 0.04232824, 0.04237565),
        Vec3::new(0.0784336, 0.87846864, 0.0784336),
        Vec3::new(0.07922375, 0.07916613, 0.879143),
    );
    const OUTSET: Mat3 = Mat3::from_cols(
        Vec3::new(1.196879, -0.05289685, -0.05297164),
        Vec3::new(-0.09802088, 1.151903, -0.09804345),
        Vec3::new(-0.09902974, -0.09896118, 1.151074),
    );
    let mapped = (INSET * rgb).map(|value| {
        let x = ((crate::math::log2(value.max(1e-7)) + 12.47393) / 16.5).clamp(0.0, 1.0);
        let x = contrast(x, slope).clamp(0., 1.);
        (((((15.5 * x - 40.14) * x + 31.96) * x - 6.868) * x + 0.4298) * x + 0.1191) * x - 0.00232
    });
    (OUTSET * mapped).clamp(Vec3::ZERO, Vec3::ONE)
}

fn ocio(rgb: Vec3, slope: f32) -> Vec3 {
    const INSET: Mat3 = Mat3::from_cols(
        Vec3::new(0.544813, 0.14041553, 0.088811904),
        Vec3::new(0.37379614, 0.75414324, 0.1788851),
        Vec3::new(0.081390865, 0.10544121, 0.732303),
    );
    const OUTSET: Mat3 = Mat3::from_cols(
        Vec3::new(1.964894, -0.29930907, -0.16435644),
        Vec3::new(-0.85600793, 1.3263919, -0.2382074),
        Vec3::new(-0.10888612, -0.027082814, 1.4025638),
    );
    let inset = INSET * rgb;
    let mut mapped = inset.map(|value| {
        let x = contrast((value.max(1e-10).log2() + 12.473931) / 16.5, slope).clamp(-10.0, 10.0);
        let offset = x - 10.0 / 16.5;
        let scale = if offset < 0.0 { -0.5656756 } else { 0.7151983 };
        let t = 2.4 * offset / scale;
        let y = scale * (t / (1.0 + t * t.sqrt()).powf(2.0 / 3.0)) + 0.4894371;
        y.max(0.0).powf(2.4)
    });

    // The channel curve is monotone, so the hue sextant never changes.
    // Blend the middle channel within that sextant to avoid angle wrapping.
    let pre = inset.max_element() - inset.min_element();
    let post = mapped.max_element() - mapped.min_element();
    if pre > 0.0 && post > 1e-12 {
        let hue = (inset - inset.min_element()) / pre;
        mapped = (hue * post + mapped.min_element()).lerp(mapped, 0.4);
    }
    let mut result = OUTSET * mapped;
    let low = result.min_element();
    if low < 0.0 {
        const LUMA: Vec3 = Vec3::new(0.21035114, 0.6497978, 0.1398511);
        let guard = |x: f32| 1.0 - x.clamp(0.0, 1.0).powf(0.08);
        let luma = LUMA.dot(result);
        let target = luma + (luma - low) * guard(luma);
        result -= Vec3::splat(low);
        let lifted = LUMA.dot(result);
        let adjusted = lifted * (1.0 + guard(lifted));
        if adjusted > target {
            result *= target / adjusted.max(1e-12);
        }
    }
    result.clamp(Vec3::ZERO, Vec3::ONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_pivots_at_middle_gray() {
        for mapper in [ToneMap::AgX, ToneMap::AgXOcio] {
            let f = |v, s| mapper.with_contrast(Vec3::splat(v), s).x;
            assert!(f(0.04, 1.2) < f(0.04, 1.));
            assert!((f(0.18, 1.2) - f(0.18, 1.)).abs() < 0.001);
            assert!(f(0.8, 1.2) > f(0.8, 1.));
        }
    }

    #[test]
    fn srgb_bytes_round_trip() {
        for i in 0..=255 {
            assert_eq!(ToneMap::Clip.rgba(srgb([i; 3])), [i, i, i, 255]);
        }
    }

    // Reference values from src/shading/grade/cinema_math_tests.blood.
    #[test]
    fn middle_gray() {
        let gray = Vec3::splat(0.18);
        let agx = ToneMap::AgX.apply(gray);
        assert!((encode(agx.x) * 255.0 - 127.6174).abs() < 0.01);
        assert!(ToneMap::AgXOcio.apply(gray).abs_diff_eq(gray, 1e-5));
    }

    #[test]
    fn ocio_reference_colors() {
        for (scene, display) in [
            (
                [0.00177419, 0.14785835, 0.00051397],
                [22.1298, 99.3334, 0.0],
            ),
            (
                [0.9681724, 0.01046234, 0.02661799],
                [216.2694, 65.7093, 58.1541],
            ),
            (
                [0.4855468, 0.05158089, 0.05891026],
                [177.327, 67.7384, 65.9273],
            ),
            (
                [0.04072492, 0.04074976, 0.3714573],
                [48.3137, 72.0065, 160.8387],
            ),
            (
                [0.02874058, 2.3951979, 0.00832601],
                [162.2564, 223.06, 143.1709],
            ),
            ([48.08563, 48.08049, 1.3538712], [255.0, 255.0, 247.8881]),
        ] {
            let got = ToneMap::AgXOcio.apply(Vec3::from_array(scene)).map(encode) * 255.0;
            assert!(got.abs_diff_eq(Vec3::from_array(display), 0.01), "{got:?}");
        }
    }

    #[test]
    fn fast_encoding_matches_linear_path() {
        for i in -50..=1000 {
            let rgb = Vec3::new(0.8, 0.04, 0.26) * (i as f32 / 64.0);
            let direct = ToneMap::AgX.rgba(rgb);
            let encoded = ToneMap::Clip.rgba(ToneMap::AgX.apply(rgb));
            assert!(
                direct
                    .into_iter()
                    .zip(encoded)
                    .all(|(a, b)| a.abs_diff(b) <= 1)
            );
        }
    }
}

use glam::{Vec3, Vec4};

const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

pub(super) fn straight(p: Vec4) -> Vec3 {
    if p.w > 0. {
        p.truncate() / p.w
    } else {
        Vec3::ZERO
    }
}

pub(super) fn associate(c: Vec3, a: f32) -> Vec4 {
    (c * a).extend(a)
}

pub(super) fn smooth(x: f32, lo: f32, hi: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub(super) fn luma(p: Vec4, low: f32, high: f32) -> f32 {
    smooth(straight(p).dot(LUMA), low, high) * p.w
}

/// Blend functions use straight scene-linear values, including HDR highlights.
#[derive(Clone, Copy, Debug, Default)]
pub enum Blend {
    #[default]
    Normal,
    Add,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Difference,
}

impl Blend {
    pub(super) fn apply(self, src: Vec4, dst: Vec4) -> Vec4 {
        if matches!(self, Self::Normal) {
            return src + dst * (1. - src.w);
        }
        let (s, d) = (straight(src), straight(dst));
        let b = match self {
            Self::Normal => unreachable!(),
            Self::Add => s + d,
            Self::Multiply => s * d,
            Self::Screen => s + d - s * d,
            Self::Overlay => Vec3::select(
                d.cmplt(Vec3::splat(0.5)),
                2. * s * d,
                Vec3::ONE - 2. * (Vec3::ONE - s) * (Vec3::ONE - d),
            ),
            Self::Darken => s.min(d),
            Self::Lighten => s.max(d),
            Self::Difference => (s - d).abs(),
        };
        // Only the intersection of both supports takes the blend color.
        src * (1. - dst.w) + dst * (1. - src.w) + b.extend(1.) * (src.w * dst.w)
    }
}

/// A scene-linear grade. RGB lift, signed power and gain are followed by
/// contrast and Rec. 709 luminance-preserving saturation. No display clamp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grade {
    pub stops: f32,
    pub lift: Vec3,
    pub gamma: Vec3,
    pub gain: Vec3,
    pub contrast: f32,
    pub pivot: f32,
    pub saturation: f32,
}

impl Default for Grade {
    fn default() -> Self {
        Self {
            stops: 0.,
            lift: Vec3::ZERO,
            gamma: Vec3::ONE,
            gain: Vec3::ONE,
            contrast: 1.,
            pivot: 0.18,
            saturation: 1.,
        }
    }
}

impl Grade {
    pub(super) fn valid(self) -> bool {
        (-16.0..=16.).contains(&self.stops)
            && self.lift.is_finite()
            && self.gamma.is_finite()
            && self.gamma.min_element() > 0.
            && self.gain.is_finite()
            && self.gain.min_element() >= 0.
            && self.contrast.is_finite()
            && self.contrast >= 0.
            && self.pivot.is_finite()
            && self.saturation.is_finite()
            && self.saturation >= 0.
    }

    pub(super) fn kernel(self) -> impl Fn(Vec4) -> Vec4 {
        let exposure = self.stops.exp2();
        let pivot = Vec3::splat(self.pivot);
        let power = self.gamma.recip();
        move |p| {
            if self == Grade::default() {
                return p;
            }
            let mut c = straight(p) * exposure + self.lift;
            if self.gamma != Vec3::ONE {
                c = Vec3::from_array(std::array::from_fn(|i| {
                    c[i].abs().powf(power[i]).copysign(c[i])
                }));
            }
            c *= self.gain;
            if self.contrast != 1. {
                c = (c - pivot) * self.contrast + pivot;
            }
            if self.saturation != 1. {
                c = Vec3::splat(c.dot(LUMA)).lerp(c, self.saturation);
            }
            associate(c, p.w)
        }
    }
}

/// Chroma key in normalized linear RGB. Darker shades of the screen match
/// the same key. Near-black pixels fade toward neutral chromaticity.
#[derive(Debug, Clone, Copy)]
pub struct Keyer {
    pub color: Vec3,
    /// Fully removed chromaticity distance. Pure red to green is one.
    pub tolerance: f32,
    /// Smooth transition width, zero for a hard cut.
    pub feather: f32,
    /// Fraction of screen-hue contamination to neutralize.
    pub spill: f32,
    /// Overall key and spill correction amount.
    pub strength: f32,
}

impl Default for Keyer {
    fn default() -> Self {
        Self {
            color: Vec3::Y,
            tolerance: 0.08,
            feather: 0.2,
            spill: 0.75,
            strength: 1.,
        }
    }
}

impl Keyer {
    pub(super) fn valid(self) -> bool {
        self.color.is_finite()
            && self.color.min_element() >= 0.
            && self.color.element_sum().is_normal()
            && [self.tolerance, self.feather, self.spill, self.strength]
                .into_iter()
                .all(|v| (0.0..=1.).contains(&v))
    }

    pub(super) fn kernel(self) -> impl Fn(Vec4) -> Vec4 {
        let key = self.color / self.color.element_sum();
        let axis = key - Vec3::splat(1. / 3.);
        let correction = key - Vec3::splat(key.dot(LUMA));
        let denom = axis.length_squared();
        move |p| {
            if self.strength == 0. || p.w == 0. {
                return p;
            }
            let c = straight(p);
            let rgb = c.max(Vec3::ZERO);
            let sum = rgb.element_sum();
            let floor = 1. / 255.;
            let prop = (rgb + Vec3::splat((floor - sum).max(0.) / 3.)) / sum.max(floor);
            let distance = prop.distance(key) * std::f32::consts::FRAC_1_SQRT_2;
            let keep = if self.feather == 0. {
                if distance <= self.tolerance { 0. } else { 1. }
            } else {
                smooth(distance, self.tolerance, self.tolerance + self.feather)
            };
            let a = p.w * (1. - self.strength * (1. - keep));
            if a == 0. {
                return Vec4::ZERO;
            }
            // The correction is orthogonal to luma. Limit its magnitude
            // so neutralization never drives a positive channel negative.
            let mut spill = 0.;
            if denom > 1e-8 {
                spill = (rgb.dot(axis) / denom).max(0.) * self.spill * self.strength;
                for i in 0..3 {
                    if correction[i] > 0. {
                        spill = spill.min(rgb[i] / correction[i]);
                    }
                }
            }
            associate(c - correction * spill, a)
        }
    }
}

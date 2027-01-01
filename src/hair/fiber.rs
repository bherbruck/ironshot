//! Circular dielectric fibre model. Longitudinal scattering is the
//! azimuthal marginal of a spherical exponential. Conditional azimuths
//! follow truncated logistic distributions centred on cylinder ray paths.
//! The returned kernel already includes projection into solid angle.
//!
//! Formulation follows d'Eon et al., *An Energy-Conserving Hair
//! Reflectance Model* (2011), and Chiang et al., *A Practical and
//! Controllable Hair and Fur Model for Production Path Tracing* (2016).

use glam::{Vec3, Vec4, vec3};
use std::f32::consts::{PI, TAU};

#[cfg(test)]
mod tests;

/// A circular fibre, simulated as a single scattering event. The model
/// includes surface reflection, through transmission, internal reflection
/// and the sum of subsequent internal bounces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fiber {
    /// Optical depth along one diameter at normal incidence. A component
    /// of one transmits exp(-1) before Fresnel losses.
    pub absorption: Vec3,
    /// Refractive index relative to air, in 1.01..3.
    pub ior: f32,
    /// Perceptual width of the highlight along the axis, in 0.02..1.
    pub longitudinal: f32,
    /// Perceptual width around the cross section, in 0.02..1.
    pub azimuthal: f32,
    /// Cuticle tilt in radians, signed relative to root-to-tip direction.
    pub tilt: f32,
}

impl Default for Fiber {
    fn default() -> Self {
        Self {
            absorption: vec3(0.6, 1.1, 2.4),
            ior: 1.55,
            longitudinal: 0.28,
            azimuthal: 0.32,
            tilt: 3_f32.to_radians(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FiberError {
    #[error("invalid fibre parameters (check absorption, index, roughness and tilt)")]
    Parameters,
    #[error("expected normalized pigment load, redness and linear RGB dye in [0, 1]")]
    Pigment,
    #[error("expected finite nonzero directions and a signed impact parameter in [-1, 1]")]
    Frame,
    #[error("fibre instance index is outside the scene")]
    Instance,
    #[error("expected a strand mesh with regular root-to-tip UV rows")]
    Geometry,
    #[error("use a non-transmitting base material for the fibre override")]
    Transmission,
}

/// Projected scattering value and its importance sampling density, both
/// per steradian. Multiply the value directly by incident radiance.
#[derive(Clone, Copy, Debug, Default)]
pub struct FiberResponse {
    pub value: Vec3,
    pub pdf: f32,
}

/// A sample over the entire sphere. The path throughput multiplier
/// `weight` is the projected scattering value divided by `pdf`.
#[derive(Clone, Copy, Debug)]
pub struct FiberSample {
    pub direction: Vec3,
    pub weight: Vec3,
    pub pdf: f32,
}

impl Fiber {
    /// Approximate pigment concentrations. More eumelanin darkens the
    /// fibre. Pheomelanin produces warmer copper and red shades.
    #[must_use]
    pub fn melanin(eumelanin: f32, pheomelanin: f32) -> Self {
        Self {
            absorption: vec3(0.838, 1.394, 2.74) * eumelanin + vec3(0.374, 0.8, 2.1) * pheomelanin,
            ..Self::default()
        }
    }

    /// Bloodshot pigment controls. The normalized load sets the optical
    /// density, redness sets the fraction of pheomelanin, and the dye
    /// multiplies the linear bundle reflectance of unpigmented hair.
    /// White leaves the natural pigment unchanged.
    pub fn pigment(load: f32, redness: f32, dye: Vec3, azimuthal: f32) -> Result<Self, FiberError> {
        if !(0.0..=1.).contains(&load)
            || !(0.0..=1.).contains(&redness)
            || !dye.is_finite()
            || dye.min_element() < 0.
            || dye.max_element() > 1.
        {
            return Err(FiberError::Pigment);
        }
        if !(0.02..=1.).contains(&azimuthal) {
            return Err(FiberError::Parameters);
        }
        let density = -(1. - load).max(1e-4).ln();
        let mut fiber = Self::melanin(density * (1. - redness), density * redness);
        fiber.azimuthal = azimuthal;
        let a = dye.max(Vec3::splat(1e-10)).map(f32::ln) / fiber.bundle_scale();
        // The fit gives depth per radius. This model stores a full chord.
        fiber.absorption += 2. * a * a;
        Ok(fiber)
    }

    fn bundle_scale(self) -> f32 {
        let n = self.azimuthal;
        5.969 + n * (-0.215 + n * (2.532 + n * (-10.73 + n * (5.574 + 0.245 * n))))
    }

    /// Approximate linear bundle colour for a preview material, using the
    /// inverse of the reflectance fit in [Self::pigment].
    #[must_use]
    pub fn bundle_color(self) -> Vec3 {
        ((0.5 * self.absorption).map(f32::sqrt) * -self.bundle_scale()).exp()
    }

    #[must_use]
    pub fn is_valid(self) -> bool {
        self.absorption.is_finite()
            && self.absorption.min_element() >= 0.
            && (1.01..=3.).contains(&self.ior)
            && (0.02..=1.).contains(&self.longitudinal)
            && (0.02..=1.).contains(&self.azimuthal)
            && (-0.3..=0.3).contains(&self.tilt)
    }

    /// Prepare a kernel at one surface point, for many light samples.
    /// The tangent runs from root to tip. View points towards the camera.
    /// Offset is the signed cross-section coordinate in radii along
    /// `tangent.cross(view).normalize()`, with zero at the centre.
    pub fn scattering(
        self,
        tangent: Vec3,
        view: Vec3,
        offset: f32,
    ) -> Result<FiberBsdf, FiberError> {
        if !self.is_valid() {
            return Err(FiberError::Parameters);
        }
        if !(-1.0..=1.).contains(&offset) {
            return Err(FiberError::Frame);
        }
        let tangent = tangent.try_normalize().ok_or(FiberError::Frame)?;
        let view = view.try_normalize().ok_or(FiberError::Frame)?;
        Ok(self.prepare(tangent, view, offset))
    }

    pub(crate) fn prepare(self, tangent: Vec3, view: Vec3, h: f32) -> FiberBsdf {
        let side = tangent
            .cross(view)
            .try_normalize()
            .unwrap_or_else(|| tangent.any_orthonormal_vector());
        let front = side.cross(tangent);
        let sin_o = tangent.dot(view).clamp(-1., 1.);
        let cos_o = complement(sin_o);
        let cos_t = complement(sin_o / self.ior);
        let sin_gamma_t = h * cos_o / (self.ior * cos_t);
        let gamma_t = sin_gamma_t.asin();
        let gamma_o = h.asin();

        // Fresnel at the outer wall, then Beer attenuation along a chord.
        let f = fresnel(cos_o * complement(h), self.ior);
        let transmittance = (-self.absorption * (complement(sin_gamma_t) / cos_t)).exp();
        let through = transmittance * (1. - f).powi(2);
        let loop_gain = transmittance * f;
        let internal = through * loop_gain;
        let tail = internal * loop_gain / (Vec3::ONE - loop_gain).max(Vec3::splat(f32::EPSILON));
        let energy = [Vec3::splat(f), through, internal, tail];
        let importance = energy.map(|v| v.dot(vec3(0.2126, 0.7152, 0.0722)));
        let total = importance.iter().sum::<f32>();

        let b = self.longitudinal;
        let v = (0.726 * b + 0.812 * b * b + 3.7 * b.powi(20)).powi(2);
        let b = self.azimuthal;
        let scale = (PI / 8.).sqrt() * (0.265 * b + 1.194 * b * b + 5.372 * b.powi(22));
        let theta = sin_o.asin();
        let lobes = std::array::from_fn(|p| {
            let shift = [-2., 1., 4., 0.][p] * self.tilt;
            let (sin, cos) = (theta - shift).sin_cos();
            let variance = v * [1., 0.25, 4., 4.][p];
            // Positive gamma points along tangent × view. One internal
            // transit rotates the exiting ray by π - 2 gamma_t.
            let phi = 2. * gamma_o + p as f32 * (PI - 2. * gamma_t);
            Lobe {
                sin,
                cos: cos.abs(),
                phi,
                variance,
                mass: -(-2. / variance).exp_m1(),
                energy: energy[p],
                probability: importance[p] / total,
            }
        });
        FiberBsdf {
            tangent,
            front,
            side,
            lobes,
            scale,
            span: (0.5 * PI / scale).tanh(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Lobe {
    sin: f32,
    cos: f32,
    phi: f32,
    variance: f32,
    /// Integral of exp((x - 1) / variance) over [-1, 1], divided by variance.
    mass: f32,
    energy: Vec3,
    probability: f32,
}

/// A prepared conditional distribution for one view and fibre intersection.
#[derive(Clone, Debug)]
pub struct FiberBsdf {
    tangent: Vec3,
    front: Vec3,
    side: Vec3,
    lobes: [Lobe; 4],
    scale: f32,
    span: f32,
}

impl FiberBsdf {
    /// Integrated energy over all directions, per colour channel.
    #[must_use]
    pub fn albedo(&self) -> Vec3 {
        self.lobes.iter().map(|l| l.energy).sum()
    }

    /// Evaluate a unit direction pointing towards the light. The measure
    /// is dω = d(sin θ) dφ. Do not multiply by another surface cosine.
    #[must_use]
    pub fn evaluate(&self, direction: Vec3) -> FiberResponse {
        let sin = self.tangent.dot(direction).clamp(-1., 1.);
        let cos = complement(sin);
        let phi = direction.dot(self.side).atan2(direction.dot(self.front));
        let mut result = FiberResponse::default();
        for (p, lobe) in self.lobes.iter().enumerate() {
            if lobe.probability == 0. {
                continue;
            }
            let azimuth = if p == 3 {
                1. / TAU
            } else {
                let delta = phi - lobe.phi;
                let delta = delta - TAU * (delta / TAU).round();
                let e = (-delta.abs() / self.scale).exp();
                e / (self.scale * self.span * (1. + e).powi(2))
            };
            let density = lobe.longitudinal(sin, cos) * azimuth;
            result.value += lobe.energy * density;
            result.pdf += lobe.probability * density;
        }
        result
    }

    /// Four independent uniform samples in [0, 1). Choose the lobe,
    /// polar angle, auxiliary rotation and azimuth respectively.
    #[must_use]
    pub fn sample(&self, u: Vec4) -> Option<FiberSample> {
        if !u.is_finite() || u.min_element() < 0. || u.max_element() >= 1. {
            return None;
        }
        let mut choice = u.x;
        let mut p = 0;
        for (i, l) in self.lobes.iter().enumerate() {
            if l.probability > 0. {
                p = i;
                if choice < l.probability {
                    break;
                }
                choice -= l.probability;
            }
        }
        let lobe = self.lobes[p];
        // Draw a spherical exponential around the reflected direction,
        // then discard its azimuth to obtain the longitudinal marginal.
        let polar = (1. + lobe.variance * (-u.y * lobe.mass).ln_1p()).clamp(-1., 1.);
        let sin =
            (-polar * lobe.sin + complement(polar) * (TAU * u.z).cos() * lobe.cos).clamp(-1., 1.);
        let phi = if p == 3 {
            TAU * u.w
        } else {
            let x = ((2. * u.w - 1.) * self.span).clamp(-1. + f32::EPSILON, 1. - f32::EPSILON);
            lobe.phi + 2. * self.scale * x.atanh()
        };
        let (s, c) = phi.sin_cos();
        let direction = (self.tangent * sin + (self.front * c + self.side * s) * complement(sin))
            .try_normalize()?;
        let response = self.evaluate(direction);
        (response.pdf > 0. && response.pdf.is_finite()).then(|| FiberSample {
            direction,
            weight: response.value / response.pdf,
            pdf: response.pdf,
        })
    }
}

impl Lobe {
    fn longitudinal(&self, sin: f32, cos: f32) -> f32 {
        // Factor exp(x) out of I0(x). Compute cos(θi+θo)-1 from a
        // squared chord to avoid cancellation for narrow highlights.
        let x = cos * self.cos / self.variance;
        let chord = (sin + self.sin).powi(2) + (cos - self.cos).powi(2);
        (-0.5 * chord / self.variance).exp() * bessel_scaled(x) / (self.variance * self.mass)
    }
}

// I0(x) exp(-x). Use the convergent even series near zero, then the
// asymptotic expansion to avoid overflow at low longitudinal roughness.
fn bessel_scaled(x: f32) -> f32 {
    if x >= 8. {
        let t = 1. / (8. * x);
        let poly = 1. + t * (1. + t * (4.5 + t * (37.5 + t * 459.375)));
        poly / (TAU * x).sqrt()
    } else {
        let q = x * x * 0.25;
        let mut term = 1.;
        let mut sum = 1.;
        for i in 1..=16 {
            term *= q / (i * i) as f32;
            sum += term;
            if term < sum * 1e-7 {
                break;
            }
        }
        sum * (-x).exp()
    }
}

fn complement(x: f32) -> f32 {
    (1. - x * x).max(0.).sqrt()
}

fn fresnel(cos: f32, eta: f32) -> f32 {
    let cos_t = complement(complement(cos) / eta);
    let rs = (cos - eta * cos_t) / (cos + eta * cos_t);
    let rp = (eta * cos - cos_t) / (eta * cos + cos_t);
    0.5 * (rs * rs + rp * rp)
}

use glam::{Vec2, Vec3};
use std::f32::consts::{PI, TAU};

/// Conditional probability density of an outgoing direction around the
/// incoming ray, per steradian. Positive g favours forward scattering.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Isotropic,
    HenyeyGreenstein(f32),
    Rayleigh,
}

impl Phase {
    #[must_use]
    pub fn is_valid(self) -> bool {
        match self {
            Self::HenyeyGreenstein(g) => g.abs() < 1.,
            _ => true,
        }
    }

    /// Evaluate at the dot product of the incident and scattered rays.
    #[must_use]
    pub fn pdf(self, cosine: f32) -> f32 {
        let c = cosine.clamp(-1., 1.);
        match self {
            Self::Isotropic => 1. / (4. * PI),
            Self::Rayleigh => 3. * (1. + c * c) / (16. * PI),
            Self::HenyeyGreenstein(g) => {
                let axis = if g < 0. { -c } else { c };
                let g = g.abs();
                let d = (1. - g).powi(2) + 2. * g * (1. - axis);
                (1. - g) * (1. + g) / (4. * PI * d * d.sqrt())
            }
        }
    }

    /// Invert the polar CDF for two uniform variates in [0,1). The
    /// incident direction must have unit length.
    #[must_use]
    pub fn sample(self, forward: Vec3, uv: Vec2) -> Vec3 {
        let u = f64::from(uv.x);
        let cosine = match self {
            Self::HenyeyGreenstein(g) if g.abs() >= 1e-6 => {
                let g = f64::from(g);
                let ratio = (1. - g * g) / (1. - g + 2. * g * u);
                (1. + g * g - ratio * ratio) / (2. * g)
            }
            // μ³ + 3μ = 8u - 4, with μ = 2 sinh(t).
            Self::Rayleigh => 2. * ((4. * u - 2.).asinh() / 3.).sinh(),
            _ => 2. * u - 1.,
        }
        .clamp(-1., 1.) as f32;
        let ring = Vec2::from_angle(TAU * uv.y) * (1. - cosine * cosine).sqrt();
        let (x, y) = forward.any_orthonormal_pair();
        forward * cosine + x * ring.x + y * ring.y
    }
}

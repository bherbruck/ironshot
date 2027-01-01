//! GGX visible normals, Smith visibility and directional energy.
//!
//! Bloodshot integrates Schlick's basis functions against the same visible
//! normal distribution used for sampling. We add the OpenPBR F82 correction
//! and a piecewise-linear angular basis for thin-film Fresnel curves.

use super::super::sampling::visible;
use glam::{Vec2, Vec3, vec2, vec3};
use std::{
    f32::consts::{PI, TAU},
    sync::OnceLock,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct Ggx {
    slopes: Vec2,
    view_factor: f32,
}

fn slopes(roughness: f32, aspect: f32) -> Vec2 {
    let alpha = roughness * roughness;
    (alpha * vec2(aspect.recip(), aspect)).max(Vec2::splat(0.0004))
}

fn smith(v: Vec3, slopes: Vec2) -> f32 {
    2. * v.z / (v.z + (v * slopes.extend(1.)).length())
}

impl Ggx {
    pub fn new(view: Vec3, roughness: f32, anisotropy: f32) -> (Self, Energy) {
        let aspect = (1. - 0.92 * anisotropy.abs()).sqrt();
        let mut alpha = slopes(roughness, aspect);
        let mut v = view;
        if anisotropy < 0. {
            alpha = vec2(alpha.y, alpha.x);
            v = vec3(v.y, v.x, v.z);
        }
        let view_factor =
            0.5 / (PI * alpha.x * alpha.y * (v.z + (view * alpha.extend(1.)).length()));
        let energy = lookup(v, roughness, aspect);
        (
            Self {
                slopes: alpha,
                view_factor,
            },
            energy,
        )
    }

    pub fn sample(self, view: Vec3, disk: Vec2) -> Vec3 {
        (-view).reflect(visible(view, self.slopes, disk))
    }

    /// Reflection PDF and BRDF times projected solid angle, before Fresnel.
    pub fn response(self, half: Vec3, light: Vec3) -> (f32, f32) {
        let d = (half / self.slopes.extend(1.)).length_squared();
        let pdf = self.view_factor / (d * d);
        (pdf, pdf * smith(light, self.slopes))
    }
}

pub(crate) const NODES: usize = 17;
pub(crate) const SIDE: usize = 32;
const STRETCH: usize = 8;
pub(crate) const HEADINGS: usize = 5;
const DRAWS: usize = 256;

#[derive(Default, Clone, Copy)]
pub(crate) struct Energy {
    // Integrals of 1, (1 - V.H)^5 and the F82 correction.
    pub moments: Vec3,
    film: [f32; NODES],
}

impl Energy {
    fn mix(self, other: Self, t: f32) -> Self {
        Self {
            moments: self.moments.lerp(other.moments, t),
            film: std::array::from_fn(|i| self.film[i] + t * (other.film[i] - self.film[i])),
        }
    }

    pub fn project(self, curve: &[Vec3; NODES]) -> Vec3 {
        self.film
            .iter()
            .zip(curve)
            .map(|(&weight, &color)| weight * color)
            .sum()
    }

    fn integrate(view: Vec3, alpha: Vec2, disk: &[Vec2]) -> Self {
        let mut energy = Self::default();
        for &point in disk {
            let h = visible(view, alpha, point);
            let light = (-view).reflect(h);
            if light.z <= 0. {
                continue;
            }
            let mu = view.dot(h).clamp(0., 1.);
            let scale = smith(light, alpha) / disk.len() as f32;
            energy.moments += scale * basis(mu);
            let (i, frac) = interval(mu, NODES);
            energy.film[i] += scale * (1. - frac);
            energy.film[i + 1] += scale * frac;
        }
        energy
    }
}

/// Schlick plus the F82 shape normalized to one at cosine 1/7.
pub fn basis(mu: f32) -> Vec3 {
    let p = (1. - mu).powi(5);
    vec3(1., p, mu * (1. - mu) * p * (7. / (6_f32 / 7.).powi(6)))
}

fn interval(x: f32, size: usize) -> (usize, f32) {
    let u = x.clamp(0., 1.) * (size - 1) as f32;
    let i = (u as usize).min(size - 2);
    (i, u - i as f32)
}

// Each slice is populated on first use. An isotropic finish needs only
// one. All threads use the same Hammersley quadrature and interpolation.
fn slice(stretch: usize, heading: usize, view_z: f32, roughness: f32) -> Energy {
    static TABLE: [OnceLock<Box<[Energy]>>; STRETCH * HEADINGS] =
        [const { OnceLock::new() }; STRETCH * HEADINGS];
    let heading = if stretch == 0 { 0 } else { heading };
    let index = HEADINGS * stretch + heading;
    let grid = TABLE[index].get_or_init(|| {
        let aspect = 1. - (1. - 0.08_f32.sqrt()) * stretch as f32 / (STRETCH - 1) as f32;
        let x2 = heading as f32 / (HEADINGS - 1) as f32;
        let xy = vec2(x2.sqrt(), (1. - x2).sqrt());
        let disk: [Vec2; DRAWS] = std::array::from_fn(|i| {
            let phase = TAU * (i as f32 + 0.5) / DRAWS as f32;
            let radial = i.reverse_bits() >> (usize::BITS - DRAWS.ilog2());
            Vec2::from_angle(phase) * ((radial as f32 + 0.5) / DRAWS as f32).sqrt()
        });
        let mut rows = Vec::with_capacity(SIDE * SIDE);
        for j in 0..SIDE {
            let a = slopes(j as f32 / (SIDE - 1) as f32, aspect);
            for i in 0..SIDE {
                let z = (i as f32 / (SIDE - 1) as f32).powi(2).max(1e-5);
                let v = (xy * (1. - z * z).sqrt()).extend(z);
                rows.push(Energy::integrate(v, a, &disk));
            }
        }
        rows.into_boxed_slice()
    });
    let (x, u) = interval(view_z.sqrt(), SIDE);
    let (y, v) = interval(roughness, SIDE);
    let row = |j: usize| grid[j * SIDE + x].mix(grid[j * SIDE + x + 1], u);
    row(y).mix(row(y + 1), v)
}

pub(crate) fn lookup(v: Vec3, roughness: f32, aspect: f32) -> Energy {
    if aspect == 1. {
        return slice(0, 0, v.z, roughness);
    }
    let (s, t) = interval((1. - aspect) / (1. - 0.08_f32.sqrt()), STRETCH);
    let (h, u) = interval(
        v.x * v.x / v.truncate().length_squared().max(1e-7),
        HEADINGS,
    );
    let pair = |i| slice(i, h, v.z, roughness).mix(slice(i, h + 1, v.z, roughness), u);
    pair(s).mix(pair(s + 1), t)
}

//! Exterior air / film / dielectric reflection, two-way absorption in a
//! clear coat and the energy-preserving Oren–Nayar diffuse model.

use glam::{Vec3, vec3};
use std::f32::consts::{FRAC_1_PI, PI, TAU};

/// A dielectric film on the outer interface of a clear coat. Thickness
/// and its standard deviation are in nanometres, independent of scene scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThinFilm {
    pub weight: f32,
    pub thickness_nm: f32,
    pub variation_nm: f32,
    pub ior: f32,
}

impl Default for ThinFilm {
    fn default() -> Self {
        Self {
            weight: 0.,
            thickness_nm: 500.,
            variation_nm: 0.,
            ior: 1.5,
        }
    }
}

fn transmitted(cosine: f32, ior: f32) -> f32 {
    (1. - (1. - cosine * cosine) / (ior * ior))
        .max(1e-10)
        .sqrt()
}

impl ThinFilm {
    pub(super) fn valid(self) -> bool {
        (0.0..=1.).contains(&self.weight)
            && (0.0..=1e6).contains(&self.thickness_nm)
            && (0.0..=1e6).contains(&self.variation_nm)
            && (1.0..=3.).contains(&self.ior)
    }

    /// Unpolarized reflectance at the cosine of the incidence angle.
    /// Supply the coat index and perceptual roughness. Uses three RGB
    /// wavelengths and a finite-bandwidth approximation to interference.
    #[must_use]
    pub fn reflectance(self, cosine: f32, coat_ior: f32, roughness: f32) -> Vec3 {
        let mu = cosine.clamp(1e-5, 1.);
        let nc = coat_ior;
        let mc = transmitted(mu, nc);
        let ratio = |x: f32, y: f32| (x - y) / (x + y);
        let plain = if nc == 1. {
            0.
        } else {
            0.5 * (ratio(mu, nc * mc).powi(2) + ratio(nc * mu, mc).powi(2))
        };
        if self.weight == 0. || self.thickness_nm == 0. || self.ior == nc || self.ior == 1. {
            return Vec3::splat(plain);
        }
        let nf = self.ior;
        let mf = transmitted(mu, nf);
        let sigma2 = self.variation_nm.powi(2)
            + self.thickness_nm.powi(2) * (0.0016 + (roughness.powi(2) * (1. - mf)).powi(2));
        let wave = TAU * nf * mf / vec3(610., 550., 460.);
        let phase = (2. * self.thickness_nm * wave).map(f32::cos);
        let coherence = (-2. * sigma2 * wave * wave).exp();
        // Airy reflectance for the two polarizations, blended towards
        // the incoherent multiple-reflection sum as thickness varies.
        let airy = |a: f32, b: f32| {
            let oscillation = (2. * a * b) * phase;
            let product = (a * b).powi(2);
            let mean = a * a + ((1. - a * a) * b).powi(2) / (1. - product).max(1e-8);
            let numerator = Vec3::splat(a * a + b * b) + oscillation;
            let denominator = Vec3::splat(1. + product) + oscillation;
            let exact = numerator / denominator.max(Vec3::splat(1e-8));
            Vec3::splat(mean) + (exact - Vec3::splat(mean)) * coherence
        };
        let s = airy(ratio(mu, nf * mf), ratio(nf * mf, nc * mc));
        let p = airy(ratio(nf * mu, mf), ratio(nc * mf, nf * mc));
        Vec3::splat(plain)
            .lerp((s + p) * 0.5, self.weight)
            .clamp(Vec3::ZERO, Vec3::ONE)
    }
}

pub(super) fn coat_path(color: Vec3, ior: f32, cosine: f32) -> Vec3 {
    if color == Vec3::ONE {
        color
    } else {
        color.powf(0.5 / transmitted(cosine, ior))
    }
}

pub(super) fn internal_reflectance(curve: &[Vec3], ior: f32) -> Vec3 {
    // Integrate 2 mu F(mu) on each linear segment. Reciprocity accounts
    // for the escape cone on the reverse path through the coating.
    let mut sum = Vec3::ZERO;
    for (i, pair) in curve.windows(2).enumerate() {
        let x = i as f32;
        sum += pair[0] * (x + 1. / 3.) + pair[1] * (x + 2. / 3.);
    }
    let external = sum / ((curve.len() - 1) as f32).powi(2);
    Vec3::ONE - (Vec3::ONE - external) / (ior * ior)
}

pub(super) fn darkening(color: Vec3, k: Vec3, base: Vec3, amount: f32) -> Vec3 {
    // A diffuse ray exiting the slab can be returned to the substrate by
    // total internal reflection. Sum the resulting geometric series.
    let factor = (Vec3::ONE - k) / (Vec3::ONE - k * base * color).max(Vec3::splat(1e-6));
    Vec3::ONE.lerp(factor.min(Vec3::ONE), amount)
}

fn eon_g(mu: f32) -> f32 {
    let m = mu.clamp(0., 1.);
    let s = (1. - m * m).sqrt();
    let a = s * (m.acos() - m * s);
    let b = (2. / 3.) * s * (m * (1. + s + s * s) / (1. + s) - 1.);
    (a + b) * FRAC_1_PI
}

/// Portsmouth et al. (2024). The single and multiple scattering terms
/// are evaluated together to avoid the smooth-limit singularity.
pub(super) fn diffuse(albedo: Vec3, roughness: f32, v: Vec3, l: Vec3) -> Vec3 {
    if roughness == 0. {
        return albedo * (l.z * FRAC_1_PI);
    }
    const C1: f32 = 0.5 - 2. / (3. * PI);
    const C2: f32 = 2. / 3. - 28. / (15. * PI);
    let a = (1. + C1 * roughness).recip();
    let s = v.truncate().dot(l.truncate());
    let t = if s > 0. { l.z.max(v.z).max(1e-6) } else { 1. };
    let ss = albedo * (1. + roughness * s / t).max(0.);
    let mean = a * (1. + C2 * roughness);
    let ms = albedo * albedo * mean / (Vec3::ONE - albedo * (1. - mean));
    let d = (C1 - eon_g(v.z)).max(0.) * (C1 - eon_g(l.z)).max(0.) / (C1 - C2);
    (ss + ms * (roughness * d)) * (a * FRAC_1_PI * l.z)
}

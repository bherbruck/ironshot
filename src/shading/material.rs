//! CAD surface presets and the common reflection evaluator.
//! The anisotropic GGX lobe follows Bloodshot's src/linux/trace/bsdf.c.

use super::{Iridescence, dielectric, radiance_valid, slope, srgb};
use glam::{Vec2, Vec3};
use std::f32::consts::FRAC_1_PI;

/// How the product of base-color alpha and material opacity covers a surface.
/// Refraction through the covered portion is controlled by transmission.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum AlphaMode {
    /// Ignore the alpha channel, including zero texels.
    #[default]
    Opaque,
    /// Keep a fragment exactly when its opacity reaches the cutoff.
    Mask { cutoff: f32 },
    /// Fractional coverage, independent of the dielectric model.
    Blend,
}

/// Surface parameters shared by the preview and path tracer.
/// Colors are linear RGB. Set `tangent` in world coordinates for brushed finishes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    /// RGB reflectance in [0, 1]. For a metal, the normal-incidence tint.
    pub albedo: Vec3,
    /// Linear base-color alpha multiplier, in [0, 1].
    pub opacity: f32,
    pub alpha_mode: AlphaMode,
    /// Perceptual roughness in [0, 1].
    pub roughness: f32,
    pub metallic: f32,
    /// Radiance added independently of incident light.
    pub emission: Vec3,
    /// Refractive index of the dielectric fraction at the helium d line (587.6 nm).
    pub base_ior: f32,
    /// Abbe number Vd for CPU and GPU path tracing. Zero disables dispersion.
    /// Typical crown glass has Vd near 60, while flint glass is nearer 30.
    /// Applies to transmitting solids with [Self::base_ior] above one.
    /// The rasterizer uses the reference index only.
    pub abbe: f32,
    /// Optional glTF interference film below the clearcoat.
    pub iridescence: Option<Iridescence>,
    /// Fraction of the surface covered by a dielectric coating.
    pub clearcoat: f32,
    pub coat_roughness: f32,
    pub coat_ior: f32,
    /// Dielectric transmission fraction. Use closed solids for refraction.
    pub transmission: f32,
    /// Beer–Lambert absorption coefficients in inverse scene units.
    pub absorption: Vec3,
    /// Volume collision rate per scene unit. Positive values give cloudy
    /// glass or enable the CPU random walk for opaque subsurface materials.
    /// The mean free path is the reciprocal of this value.
    pub scattering: f32,
    /// Henyey–Greenstein mean scattering cosine, strictly between -1 and 1.
    /// Positive values favor forward scattering. Zero is isotropic.
    pub phase_g: f32,
    /// Signed GGX stretch in [-1, 1]. Negative values swap the two axes.
    pub anisotropy: f32,
    /// World-space axis of positive highlight stretch, projected onto the surface.
    pub tangent: Vec3,
    /// Fraction of the diffuse response scattered below the surface.
    /// For opaque solids with positive [Self::scattering] the CPU tracer
    /// follows interior paths. Other cases use a local Burley approximation.
    pub subsurface: f32,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            albedo: Vec3::splat(0.5),
            opacity: 1.0,
            alpha_mode: AlphaMode::Opaque,
            roughness: 0.55,
            metallic: 0.0,
            emission: Vec3::ZERO,
            base_ior: 1.5,
            abbe: 0.0,
            iridescence: None,
            clearcoat: 0.0,
            coat_roughness: 0.187,
            coat_ior: 1.5,
            transmission: 0.0,
            absorption: Vec3::ZERO,
            scattering: 0.0,
            phase_g: 0.0,
            anisotropy: 0.0,
            tangent: Vec3::X,
            subsurface: 0.0,
        }
    }
}

impl Material {
    /// Effective coverage for a sampled linear alpha. Pass 1 without a map.
    #[inline]
    pub fn coverage(&self, texture_alpha: f32) -> f32 {
        match self.alpha_mode {
            AlphaMode::Opaque => 1.,
            AlphaMode::Mask { cutoff } => f32::from(self.opacity * texture_alpha >= cutoff),
            AlphaMode::Blend => (self.opacity * texture_alpha).clamp(0., 1.),
        }
    }

    /// Make a default dielectric from an 8-bit sRGB swatch.
    pub fn srgb(rgb: [u8; 3]) -> Self {
        Self {
            albedo: srgb(rgb),
            ..Self::default()
        }
    }

    /// Clear crown glass. Add absorption for a colored, thickness-dependent tint.
    pub fn glass() -> Self {
        Self {
            albedo: Vec3::ONE,
            roughness: 0.015,
            base_ior: 1.52,
            transmission: 1.0,
            ..Self::default()
        }
    }

    /// Brushed aluminum with an elongated specular highlight.
    pub fn brushed_aluminum() -> Self {
        Self {
            albedo: Vec3::new(0.913, 0.922, 0.924),
            metallic: 1.0,
            roughness: 0.33,
            anisotropy: 0.82,
            ..Self::default()
        }
    }

    /// Dyed anodized aluminum with a satin oxide coating.
    pub fn anodized(albedo: Vec3) -> Self {
        Self {
            albedo,
            metallic: 0.85,
            roughness: 0.36,
            clearcoat: 0.48,
            coat_roughness: 0.25,
            coat_ior: 1.65,
            ..Self::default()
        }
    }

    /// Moderately polished steel.
    pub fn steel() -> Self {
        Self {
            albedo: Vec3::new(0.55, 0.57, 0.58),
            metallic: 1.0,
            roughness: 0.24,
            ..Self::default()
        }
    }

    /// Black molded elastomer.
    pub fn rubber() -> Self {
        Self {
            albedo: Vec3::splat(0.018),
            roughness: 0.78,
            base_ior: 1.51,
            ..Self::default()
        }
    }

    /// Smooth pigmented ABS.
    pub fn plastic(albedo: Vec3) -> Self {
        Self {
            albedo,
            roughness: 0.33,
            base_ior: 1.54,
            ..Self::default()
        }
    }

    /// Polished copper with a red-orange reflection tint.
    pub fn copper() -> Self {
        Self {
            albedo: Vec3::new(0.955, 0.638, 0.538),
            metallic: 1.0,
            roughness: 0.20,
            ..Self::default()
        }
    }

    pub fn is_valid(&self) -> bool {
        radiance_valid(self.albedo)
            && (0.0..=1.0).contains(&self.opacity)
            && !matches!(self.alpha_mode, AlphaMode::Mask { cutoff } if !cutoff.is_finite() || cutoff < 0.)
            && self.albedo.max_element() <= 1.0
            && radiance_valid(self.emission)
            && radiance_valid(self.absorption)
            && self.scattering.is_finite()
            && self.scattering >= 0.0
            && self.phase_g.abs() < 1.0
            && self.abbe.is_finite()
            && self.abbe >= 0.0
            && self.iridescence.is_none_or(Iridescence::is_valid)
            && (self.transmission == 0.0 || self.cauchy_b() <= 0.1)
            && self.tangent.try_normalize().is_some()
            && (-1.0..=1.0).contains(&self.anisotropy)
            && [
                self.metallic,
                self.roughness,
                self.clearcoat,
                self.coat_roughness,
                self.transmission,
                self.subsurface,
            ]
            .into_iter()
            .all(|x| (0.0..=1.0).contains(&x))
            && [self.base_ior, self.coat_ior]
                .into_iter()
                .all(|x| x.is_finite() && x >= 1.0)
    }

    /// Second Cauchy coefficient in square micrometres, derived from
    /// the hydrogen F and C lines. Values above 0.1 exceed the supported
    /// range for two-term dispersion in transmitting glass.
    pub(crate) fn cauchy_b(&self) -> f32 {
        const FC: f32 = 1.0 / (0.4861 * 0.4861) - 1.0 / (0.6563 * 0.6563);
        if self.abbe > 0.0 && self.base_ior > 1.0 {
            (self.base_ior - 1.0) / self.abbe / FC
        } else {
            0.0
        }
    }

    /// Two-term Cauchy model for visible wavelengths in nanometres.
    /// The returned index never drops below air. Invalid wavelengths
    /// fall back to the reference index.
    pub fn ior_at(&self, wavelength_nm: f32) -> f32 {
        if !(380.0..=780.0).contains(&wavelength_nm) {
            return self.base_ior;
        }
        let um = 0.001 * wavelength_nm;
        let delta = 1.0 / (um * um) - 1.0 / (0.5876 * 0.5876);
        (self.base_ior + self.cauchy_b() * delta).max(1.0)
    }

    /// Beer–Lambert absorption along a straight segment inside a homogeneous solid.
    /// Excludes scattering and reflection or transmission at interfaces.
    #[inline]
    pub fn transmittance(&self, distance: f32) -> Vec3 {
        (-self.absorption * distance.max(0.0)).exp()
    }

    /// GGX slope used for evaluating and sampling the isotropic base lobe.
    #[inline]
    pub fn alpha(&self) -> f32 {
        slope(self.roughness)
    }

    /// Tangent and bitangent GGX slopes. Preserve the product while stretching.
    #[inline]
    pub fn slopes(&self) -> Vec2 {
        let alpha = self.alpha();
        let aspect = (1.0 - 0.92 * self.anisotropy.abs()).sqrt();
        let wide = alpha / aspect;
        let narrow = (alpha * aspect).max(0.0004);
        if self.anisotropy < 0.0 {
            Vec2::new(narrow, wide)
        } else {
            Vec2::new(wide, narrow)
        }
    }

    /// Orthonormal tangent frame around a unit normal. At the tangent pole
    /// the projected direction vanishes, so use a stable local frame.
    #[inline]
    pub fn basis(&self, normal: Vec3) -> (Vec3, Vec3) {
        if self.anisotropy != 0.0 {
            let cross = normal.cross(self.tangent);
            if cross.length_squared() > self.tangent.length_squared() * 1e-12 {
                let y = cross.normalize();
                return (y.cross(normal), y);
            }
        }
        normal.any_orthonormal_pair()
    }

    /// Reflectance at normal incidence.
    #[inline]
    pub fn f0(&self) -> Vec3 {
        Vec3::splat(dielectric(self.base_ior)).lerp(self.albedo, self.metallic)
    }

    // The same base-layer film colors the sampled GGX response, analytic
    // studio and preview environment. Preserve the uncoated diffuse estimate
    // supplied by each and attenuate only its dielectric portion.
    #[inline]
    pub(super) fn film_response(
        &self,
        cosine: f32,
        fresnel: Vec3,
        diffuse: Vec3,
        scale: f32,
    ) -> (Vec3, Vec3) {
        let Some(film) = self.iridescence.filter(|f| f.active()) else {
            return (fresnel, diffuse);
        };
        let mut coated = Vec3::ZERO;
        if self.metallic < 1. {
            coated = film.dielectric(cosine, self.base_ior, self.roughness);
        }
        let transmitted = self.albedo * (Vec3::ONE - coated) * ((1. - self.metallic) * scale);
        if self.metallic > 0. {
            coated = coated.lerp(
                film.metal(cosine, self.albedo, self.roughness),
                self.metallic,
            );
        }
        (
            fresnel.lerp(coated, film.factor),
            diffuse.lerp(transmitted, film.factor),
        )
    }

    /// Solid-angle density for a reflected direction under GGX visible normal
    /// sampling of the base lobe. Directions point away from the surface.
    #[inline]
    pub fn specular_pdf(&self, normal: Vec3, view: Vec3, light: Vec3) -> f32 {
        let nv = normal.dot(view);
        if nv <= 0.0 || normal.dot(light) <= 0.0 {
            return 0.0;
        }
        let half = (view + light).normalize_or_zero();
        let nh = normal.dot(half).clamp(0.0, 1.0);
        if self.anisotropy == 0.0 {
            let alpha = self.alpha();
            return 0.5 * distribution(nh, alpha) * (nv + projected_length(nv, alpha)).recip();
        }
        let lobe = Elliptic::new(self, normal);
        0.5 * lobe.distribution(half, nh) * (nv + lobe.projected_length(view, nv)).recip()
    }

    /// Reflection BRDF excluding the incident cosine and emission. All
    /// directions are unit length and point away from the surface.
    #[inline]
    pub fn brdf(&self, normal: Vec3, view: Vec3, light: Vec3) -> Vec3 {
        let nv = normal.dot(view);
        let nl = normal.dot(light);
        if nv <= 0.0 || nl <= 0.0 {
            return Vec3::ZERO;
        }
        let half = (view + light).normalize_or_zero();
        let nh = normal.dot(half).clamp(0.0, 1.0);
        let vh = view.dot(half).clamp(0.0, 1.0);
        let edge = (1.0 - vh).powi(5);
        let gloss = |alpha| {
            let v = projected_length(nv, alpha);
            let l = projected_length(nl, alpha);
            distribution(nh, alpha) * joint_visibility(nv, nl, v, l)
        };
        let specular = if self.anisotropy == 0.0 {
            gloss(self.alpha())
        } else {
            let lobe = Elliptic::new(self, normal);
            let v = lobe.projected_length(view, nv);
            let l = lobe.projected_length(light, nl);
            lobe.distribution(half, nh) * joint_visibility(nv, nl, v, l)
        };
        // Schlick's grazing term stays nonzero even at matched indices.
        // Use the true interface response before mixing in the conductor.
        let reflection = super::fresnel(vh, self.base_ior.recip()).0;
        let mut fresnel = Vec3::splat(reflection);
        if self.metallic > 0. {
            let gain = super::energy::metal_gain(nv, self.roughness, self.albedo);
            let metal = self.albedo.lerp(Vec3::ONE, edge) * gain;
            fresnel = fresnel.lerp(metal, self.metallic);
        }
        let kd = 1.0 - reflection;
        let diffuse = self.albedo * (kd * (1.0 - self.metallic) * FRAC_1_PI);
        let (fresnel, mut diffuse) = self.film_response(vh, fresnel, diffuse, FRAC_1_PI);
        diffuse *= 1.0 - self.transmission;
        if self.subsurface > 0.0 {
            // Burley's local approximation to Hanrahan–Krueger scattering.
            let grazing = self.roughness * vh * vh;
            let scatter = |cosine: f32| 1.0 + (grazing - 1.0) * (1.0 - cosine).powi(5);
            let factor =
                1.25 * (scatter(nl) * scatter(nv) * ((nl + nv).max(1e-6).recip() - 0.5) + 0.5);
            diffuse *= 1.0 + self.subsurface * (factor - 1.0);
        }
        let base = diffuse + fresnel * specular;
        if self.clearcoat <= 0.0 {
            return base;
        }
        let coat = self.clearcoat * super::fresnel(vh, self.coat_ior.recip()).0;
        base.lerp(Vec3::splat(gloss(slope(self.coat_roughness))), coat)
    }
}

// Length of a unit vector after stretching its tangential components.
#[inline]
fn projected_length(cosine: f32, alpha: f32) -> f32 {
    let c2 = cosine * cosine;
    (c2 + alpha * alpha * (1.0 - c2)).sqrt()
}

// Height-correlated Smith G2 / (4 N.V N.L). Masking and shadowing share
// the height of the microfacet. The visible-normal PDF still uses G1.
#[inline]
fn joint_visibility(nv: f32, nl: f32, v: f32, l: f32) -> f32 {
    0.5 / (nl * v + nv * l).max(1e-30)
}

#[inline]
fn distribution(nh: f32, alpha: f32) -> f32 {
    let h2 = nh * nh;
    FRAC_1_PI * (alpha / ((1.0 - h2) + h2 * alpha * alpha)).powi(2)
}

struct Elliptic {
    x: Vec3,
    y: Vec3,
    slopes: Vec2,
}

impl Elliptic {
    #[inline]
    fn new(m: &Material, normal: Vec3) -> Self {
        let (x, y) = m.basis(normal);
        Self {
            x,
            y,
            slopes: m.slopes(),
        }
    }
    #[inline]
    fn projection(&self, dir: Vec3) -> Vec2 {
        Vec2::new(self.x.dot(dir), self.y.dot(dir))
    }
    #[inline]
    fn distribution(&self, half: Vec3, nh: f32) -> f32 {
        let h = self.projection(half) / self.slopes;
        let d = h.length_squared() + nh * nh;
        FRAC_1_PI / (self.slopes.x * self.slopes.y * d * d)
    }
    #[inline]
    fn projected_length(&self, dir: Vec3, cosine: f32) -> f32 {
        let v = self.projection(dir) * self.slopes;
        (v.length_squared() + cosine * cosine).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_valid_and_extended_inputs_are_checked() {
        let blue = Vec3::new(0.05, 0.21, 0.63);
        for mat in [
            Material::glass(),
            Material::steel(),
            Material::anodized(blue),
            Material::plastic(blue),
            Material::rubber(),
            Material::brushed_aluminum(),
            Material::copper(),
        ] {
            assert!(mat.is_valid());
            assert!(mat.brdf(Vec3::Y, Vec3::Y, Vec3::Y).is_finite());
        }
        let base = Material::default();
        for mat in [
            Material {
                tangent: Vec3::ZERO,
                ..base
            },
            Material {
                transmission: -0.1,
                ..base
            },
            Material {
                subsurface: 1.01,
                ..base
            },
            Material {
                absorption: -Vec3::Z,
                ..base
            },
            Material {
                scattering: -0.1,
                ..base
            },
            Material {
                phase_g: 1.0,
                ..base
            },
            Material {
                phase_g: -1.0,
                ..base
            },
            Material {
                anisotropy: f32::NAN,
                ..base
            },
        ] {
            assert!(!mat.is_valid());
        }
    }

    #[test]
    fn metallic_blends_the_two_endpoint_brdfs() {
        let mut m = Material {
            albedo: Vec3::new(0.93, 0.22, 0.03),
            roughness: 0.4,
            ..Default::default()
        };
        let l = Vec3::new(1., 0., 1.).normalize();
        let dielectric = m.brdf(Vec3::Z, Vec3::Z, l);
        m.metallic = 1.;
        let metal = m.brdf(Vec3::Z, Vec3::Z, l);
        m.metallic = 0.35;
        assert!(
            m.brdf(Vec3::Z, Vec3::Z, l)
                .abs_diff_eq(dielectric.lerp(metal, 0.35), 1e-6)
        );
    }

    #[test]
    fn glass_attenuates_per_unit_and_has_no_diffuse_lobe() {
        let clear = Material::glass();
        let tinted = Material {
            absorption: Vec3::new(0.5, 0.2, 0.0),
            ..clear
        };
        assert_eq!(tinted.transmittance(0.0), Vec3::ONE);
        let step = tinted.transmittance(1.0);
        assert!(tinted.transmittance(2.0).abs_diff_eq(step * step, 1e-6));
        assert!(step.x < step.y && step.y < step.z && step.z == 1.0);
        let black = Material {
            albedo: Vec3::ZERO,
            ..clear
        };
        let l = Vec3::new(1.0, 1.0, 0.0).normalize();
        assert_eq!(
            clear.brdf(Vec3::Y, Vec3::Y, l),
            black.brdf(Vec3::Y, Vec3::Y, l)
        );
    }

    #[test]
    fn low_index_grazing_reflection_uses_dielectric_fresnel() {
        let view = Vec3::new(15_f32.sqrt(), 0., 1.) * 0.25;
        let light = Vec3::new(-view.x, 0., view.z);
        let mut m = Material {
            albedo: Vec3::ZERO,
            roughness: 1.,
            base_ior: 1.,
            ..Default::default()
        };
        assert_eq!(m.brdf(Vec3::Z, view, light), Vec3::ZERO);
        // Symmetric incidence at unit slope gives BRDF = F/pi here.
        m.base_ior = 1.085;
        let f = m.brdf(Vec3::Z, view, light).x / FRAC_1_PI;
        assert!((f - 0.0835165).abs() < 1e-5, "{f}");
    }

    #[test]
    fn rough_white_conductor_returns_incident_energy() {
        // Integrate outgoing radiance over a unit environment independently
        // of the VNDF sampler and the directional-energy table generator.
        for roughness in [0.5, 0.8, 1.] {
            let m = Material {
                roughness,
                metallic: 1.,
                albedo: Vec3::ONE,
                ..Default::default()
            };
            for z in [0.3_f32, 0.65, 1.] {
                let v = Vec3::new((1. - z * z).sqrt(), 0., z);
                let mut sum = 0_f64;
                for i in 0..128 {
                    let mu = (i as f32 + 0.5) / 128.;
                    let r = (1. - mu * mu).sqrt();
                    for j in 0..256 {
                        let (s, c) = (std::f32::consts::TAU * j as f32 / 256.).sin_cos();
                        let l = Vec3::new(r * c, r * s, mu);
                        sum += f64::from(m.brdf(Vec3::Z, v, l).x * mu);
                    }
                }
                let flux = sum * std::f64::consts::TAU / (128. * 256.);
                assert!((flux - 1.).abs() < 0.002, "{roughness} {z} {flux}");
            }
        }
    }

    #[test]
    fn grazing_reflection_shares_height_but_pdf_conditions_only_on_view() {
        // At unit slope and symmetric incidence, D = 1/pi and
        // G2/(4 cos²) = 1/(4 cos). With cos = 1/4 these cancel to D.
        let v = Vec3::new(15.0_f32.sqrt(), 0., 1.) * 0.25;
        let l = Vec3::new(-v.x, 0., v.z);
        let metal = Material {
            metallic: 1.,
            roughness: 1.,
            albedo: Vec3::ONE,
            ..Default::default()
        };
        let value = metal.brdf(Vec3::Z, v, l);
        // The white conductor also restores the missing multiple bounces.
        let energy = 1. - v.z * (1. + v.z.recip()).ln();
        assert!(value.abs_diff_eq(Vec3::splat(FRAC_1_PI / energy), 3e-4));
        let pdf = metal.specular_pdf(Vec3::Z, v, l);
        assert!((pdf - 0.5 * FRAC_1_PI / (1. + v.z)).abs() < 1e-6);

        // A coat over a perfectly absorbing index-matched substrate
        // isolates the same visibility term times dielectric Fresnel.
        let coated = Material {
            albedo: Vec3::ZERO,
            base_ior: 1.,
            clearcoat: 1.,
            coat_roughness: 1.,
            coat_ior: 1.5,
            ..Default::default()
        };
        let f = crate::shading::fresnel(v.z, coated.coat_ior.recip()).0;
        assert!(
            coated
                .brdf(Vec3::Z, v, l)
                .abs_diff_eq(Vec3::splat(FRAC_1_PI * f), 1e-6)
        );
    }

    #[test]
    fn signed_stretch_rotates_both_highlights_and_density() {
        let m = Material::brushed_aluminum();
        let swapped = Material {
            anisotropy: -m.anisotropy,
            ..m
        };
        let n = Vec3::Z;
        let x = (n + 0.35 * Vec3::X).normalize();
        let y = (n + 0.35 * Vec3::Y).normalize();
        assert!(m.brdf(n, n, x).x > m.brdf(n, n, y).x);
        assert!(m.brdf(n, n, x).abs_diff_eq(swapped.brdf(n, n, y), 1e-5));
        assert_eq!(m.specular_pdf(n, n, x), swapped.specular_pdf(n, n, y));
        assert!(m.specular_pdf(n, n, x) > m.specular_pdf(n, n, y));
        let (u, v) = m.basis(Vec3::X);
        assert!(u.cross(v).abs_diff_eq(Vec3::X, 1e-6));
    }

    #[test]
    fn local_scattering_changes_diffuse_and_preserves_reciprocity() {
        let mat = Material::plastic(Vec3::splat(0.75));
        let wax = Material {
            subsurface: 1.0,
            ..mat
        };
        let l = Vec3::new(1.0, 0.0, 0.3).normalize();
        let v = Vec3::new(0.0, 1.0, 0.6).normalize();
        let n = Vec3::Z;
        assert!((mat.brdf(n, v, l) - wax.brdf(n, v, l)).length() > 0.01);
        assert!(wax.brdf(n, v, l).abs_diff_eq(wax.brdf(n, l, v), 1e-5));
    }
}

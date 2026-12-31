//! Opaque studio surfaces and lights shared by the preview and transport renderers.
//! All RGB quantities are linear Rec. 709 until [`Lighting::rgba`].
//!
//! This subset of Bloodshot's Material3D uses isotropic, single-scatter GGX with
//! separable Smith masking (src/linux/trace/bsdf.c), Schlick Fresnel, Lambert
//! diffuse and an optional dielectric top coat.

mod grade;
mod studio;
pub use grade::{ToneMap, srgb};
pub use studio::Studio;

use glam::Vec3;
use std::f32::consts::FRAC_1_PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    /// RGB reflectance in [0, 1]. For a metal, the normal-incidence tint.
    pub albedo: Vec3,
    /// Perceptual roughness in [0, 1].
    pub roughness: f32,
    pub metallic: f32,
    /// Radiance added independently of incident light.
    pub emission: Vec3,
    /// Refractive index of the dielectric fraction.
    pub base_ior: f32,
    /// Fraction of the surface covered by a dielectric coating.
    pub clearcoat: f32,
    pub coat_roughness: f32,
    pub coat_ior: f32,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            albedo: Vec3::splat(0.5),
            roughness: 0.55,
            metallic: 0.0,
            emission: Vec3::ZERO,
            base_ior: 1.5,
            clearcoat: 0.0,
            coat_roughness: 0.187,
            coat_ior: 1.5,
        }
    }
}

fn radiance_valid(rgb: Vec3) -> bool {
    rgb.is_finite() && rgb.min_element() >= 0.0
}

#[inline]
fn dielectric(ior: f32) -> f32 {
    ((ior - 1.0) / (ior + 1.0)).powi(2)
}

#[inline]
fn slope(roughness: f32) -> f32 {
    roughness.powi(2).max(0.001)
}

// Smith G1 divided by twice the cosine. Cancelling the numerator
// analytically keeps the response finite as either direction grazes.
#[inline]
fn visibility(cosine: f32, alpha: f32) -> f32 {
    let c2 = cosine * cosine;
    (cosine + (c2 + alpha * alpha * (1.0 - c2)).sqrt()).recip()
}

#[inline]
fn distribution(nh: f32, alpha: f32) -> f32 {
    let h2 = nh * nh;
    // Preserve alpha squared at the specular peak even for a very small slope.
    FRAC_1_PI * (alpha / ((1.0 - h2) + h2 * alpha * alpha)).powi(2)
}

impl Material {
    /// Make a default dielectric from an 8-bit sRGB swatch.
    pub fn srgb(rgb: [u8; 3]) -> Self {
        Self {
            albedo: srgb(rgb),
            ..Self::default()
        }
    }

    pub fn is_valid(&self) -> bool {
        radiance_valid(self.albedo)
            && self.albedo.max_element() <= 1.0
            && radiance_valid(self.emission)
            && [
                self.metallic,
                self.roughness,
                self.clearcoat,
                self.coat_roughness,
            ]
            .into_iter()
            .all(|x| (0.0..=1.0).contains(&x))
            && [self.base_ior, self.coat_ior]
                .into_iter()
                .all(|x| x.is_finite() && x >= 1.0)
    }

    /// GGX slope used for both evaluating and sampling the base lobe.
    #[inline]
    pub fn alpha(&self) -> f32 {
        slope(self.roughness)
    }

    /// Reflectance at normal incidence.
    #[inline]
    pub fn f0(&self) -> Vec3 {
        Vec3::splat(dielectric(self.base_ior)).lerp(self.albedo, self.metallic)
    }

    /// Solid-angle density for a reflected direction under GGX visible normal
    /// sampling of the base lobe. Directions point away from the surface.
    #[inline]
    pub fn specular_pdf(&self, normal: Vec3, view: Vec3, light: Vec3) -> f32 {
        let nv = normal.dot(view);
        if nv <= 0.0 || normal.dot(light) <= 0.0 {
            return 0.0;
        }
        let nh = normal
            .dot((view + light).normalize_or_zero())
            .clamp(0.0, 1.0);
        let alpha = self.alpha();
        0.5 * distribution(nh, alpha) * visibility(nv, alpha)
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
        let edge = (1.0 - view.dot(half).clamp(0.0, 1.0)).powi(5);
        let gloss = |alpha| distribution(nh, alpha) * visibility(nv, alpha) * visibility(nl, alpha);
        let fresnel = self.f0().lerp(Vec3::ONE, edge);
        let diffuse = (Vec3::ONE - fresnel) * self.albedo * ((1.0 - self.metallic) * FRAC_1_PI);
        let base = diffuse + fresnel * gloss(self.alpha());
        if self.clearcoat <= 0.0 {
            return base;
        }
        let coat = self.clearcoat * (edge + dielectric(self.coat_ior) * (1.0 - edge));
        base.lerp(Vec3::splat(gloss(slope(self.coat_roughness))), coat)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectionalLight {
    /// World-space unit vector pointing towards the source.
    pub direction: Vec3,
    pub radiance: Vec3,
}

impl DirectionalLight {
    /// Normalizes the direction. A zero vector fails [`Lighting::is_valid`].
    pub fn new(direction: Vec3, radiance: Vec3) -> Self {
        Self {
            direction: direction.normalize_or_zero(),
            radiance,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lighting {
    pub lights: Vec<DirectionalLight>,
    /// Camera backdrop, in scene-linear RGB.
    pub background: Vec3,
    /// Uniform incident radiance from the studio environment.
    pub ambient: Vec3,
    /// Optional HDR softboxes. Independent of the camera backdrop.
    pub studio: Option<Studio>,
    /// Exposure offset in stops, applied only at output.
    pub exposure: f32,
    pub tone_map: ToneMap,
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            lights: vec![
                DirectionalLight::new(Vec3::new(-0.7, 1.0, 0.65), Vec3::new(3.6, 3.4, 3.1)),
                DirectionalLight::new(Vec3::new(0.9, 0.35, 0.55), Vec3::new(1.1, 1.4, 1.8)),
                DirectionalLight::new(Vec3::new(0.4, 0.65, -1.0), Vec3::new(2.6, 3.2, 4.0)),
            ],
            background: Vec3::new(0.013, 0.018, 0.028),
            ambient: Vec3::new(0.21, 0.23, 0.27),
            studio: None,
            exposure: 0.0,
            tone_map: ToneMap::default(),
        }
    }
}

impl Lighting {
    pub fn is_valid(&self) -> bool {
        radiance_valid(self.background)
            && radiance_valid(self.ambient)
            && self.studio.is_none_or(|s| s.is_valid())
            && self.exposure.is_finite()
            && self.exposure.exp2().is_finite()
            && self
                .lights
                .iter()
                .all(|light| light.direction.is_normalized() && radiance_valid(light.radiance))
    }

    /// Incident radiance for a secondary ray that leaves the scene.
    #[inline]
    pub fn environment(&self, direction: Vec3) -> Vec3 {
        self.ambient + self.studio.map_or(Vec3::ZERO, |s| s.radiance(direction))
    }

    /// Approximate the final reflection from a filtered studio dome.
    #[inline]
    pub fn indirect(&self, material: &Material, normal: Vec3, view: Vec3) -> Vec3 {
        let ambient = self.ambient * material.albedo;
        match self.studio {
            Some(studio) => ambient + studio.reflection(material, normal, view),
            None => ambient,
        }
    }

    /// Unoccluded preview with optional studio reflections.
    #[inline]
    pub fn shade(&self, material: &Material, normal: Vec3, view: Vec3) -> Vec3 {
        let mut rgb = material.emission + self.indirect(material, normal, view);
        for light in &self.lights {
            let cosine = normal.dot(light.direction);
            if cosine > 0.0 {
                rgb += material.brdf(normal, view, light.direction) * light.radiance * cosine;
            }
        }
        rgb
    }

    /// Convert scene radiance to opaque 8-bit sRGB after sample accumulation.
    #[inline]
    pub fn rgba(&self, linear: Vec3) -> [u8; 4] {
        let exposed = if self.exposure == 0.0 {
            linear
        } else {
            linear * self.exposure.exp2()
        };
        self.tone_map.rgba(exposed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_surfaces_and_light_directions() {
        assert!(Material::default().is_valid());
        assert!(Lighting::default().is_valid());
        assert!(
            !Material {
                roughness: f32::NAN,
                ..Material::default()
            }
            .is_valid()
        );
        assert!(
            !Material {
                metallic: -0.1,
                ..Material::default()
            }
            .is_valid()
        );
        assert!(
            !Lighting {
                lights: vec![DirectionalLight::new(Vec3::ZERO, Vec3::ONE)],
                ..Lighting::default()
            }
            .is_valid()
        );
    }

    #[test]
    fn dielectric_and_metal_fresnel() {
        let plastic = Material::srgb([255, 32, 0]);
        let metal = Material {
            metallic: 1.0,
            ..plastic
        };
        assert!(plastic.f0().abs_diff_eq(Vec3::splat(0.04), 1e-6));
        assert_eq!(metal.f0(), metal.albedo);
        let normal = Vec3::Y;
        let reflectance = metal.brdf(normal, normal, normal);
        let pdf = metal.specular_pdf(normal, normal, normal);
        assert!((reflectance / pdf).abs_diff_eq(metal.albedo, 1e-6));
        assert_eq!(plastic.brdf(normal, normal, -normal), Vec3::ZERO);
        assert_eq!(plastic.specular_pdf(normal, normal, -normal), 0.0);
    }

    #[test]
    fn coated_surface_is_reciprocal_and_finite_at_grazing_angles() {
        let material = Material {
            clearcoat: 0.6,
            metallic: 0.4,
            roughness: 0.0,
            ..Material::default()
        };
        let light = Vec3::new(0.4, 0.3, 1.0).normalize();
        let eye = Vec3::new(1.0, 1e-6, 0.0).normalize();
        let value = material.brdf(Vec3::Y, eye, light);
        assert!(value.abs_diff_eq(material.brdf(Vec3::Y, light, eye), 1e-5));
        let mirror = material.brdf(Vec3::Y, eye, eye * Vec3::new(-1.0, 1.0, 1.0));
        assert!(mirror.is_finite() && mirror.min_element() > 0.0);
    }

    #[test]
    fn exposure_changes_output_only() {
        let material = Material {
            emission: Vec3::splat(0.25),
            ..Material::default()
        };
        let lighting = Lighting {
            ambient: Vec3::ZERO,
            lights: Vec::new(),
            exposure: 1.0,
            tone_map: ToneMap::Clip,
            ..Lighting::default()
        };
        let rgb = lighting.shade(&material, Vec3::Z, Vec3::Z);
        assert_eq!(rgb, material.emission);
        assert_eq!(lighting.rgba(rgb), [188, 188, 188, 255]);
    }
}

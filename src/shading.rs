//! Surface appearance and lights shared by the preview and path tracer.
//! RGB values are linear Rec. 709 until [`Lighting::rgba`].

pub(crate) mod energy;
mod environment;
mod grade;
mod iridescence;
mod material;
mod punctual;
mod studio;
pub use environment::{AreaLight, AreaShape, Hdri, HdriError};
pub use grade::{ToneMap, srgb};
pub use iridescence::Iridescence;
pub use material::{AlphaMode, Material};
pub use punctual::{PunctualLight, Spot};
pub use studio::Studio;

use glam::{Vec2, Vec3};
use std::sync::Arc;

fn radiance_valid(rgb: Vec3) -> bool {
    rgb.is_finite() && rgb.min_element() >= 0.0
}

#[inline]
fn dielectric(ior: f32) -> f32 {
    ((ior - 1.0) / (ior + 1.0)).powi(2)
}

/// Unpolarized reflectance and transmitted cosine. The relative index is
/// incident IOR divided by transmitted IOR, including for internal bounces.
#[inline]
pub(crate) fn fresnel(cos_in: f32, eta: f32) -> (f32, f32) {
    if eta == 1.0 {
        return (0.0, cos_in);
    }
    let sin2_out = eta * eta * (1.0 - cos_in * cos_in);
    if sin2_out >= 1.0 {
        return (1.0, 0.0);
    }
    let cos_out = (1.0 - sin2_out).sqrt();
    let rs = (eta * cos_in - cos_out) / (eta * cos_in + cos_out);
    let rp = (cos_in - eta * cos_out) / (cos_in + eta * cos_out);
    (0.5 * (rs * rs + rp * rp), cos_out)
}

#[inline]
fn slope(roughness: f32) -> f32 {
    roughness.powi(2).max(0.001)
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
    /// Point and spot sources in world space.
    pub punctual: Vec<PunctualLight>,
    /// Finite radiance cards in world space.
    pub areas: Vec<AreaLight>,
    /// Additional environment radiance, independent of the camera backdrop.
    pub hdri: Option<Arc<Hdri>>,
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
            areas: Vec::new(),
            punctual: Vec::new(),
            hdri: None,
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
            && self.areas.iter().all(AreaLight::is_valid)
            && self.punctual.iter().all(PunctualLight::is_valid)
            && self.hdri.as_ref().is_none_or(|h| h.is_valid())
            && self.exposure.is_finite()
            && self.exposure.exp2().is_finite()
            && self
                .lights
                .iter()
                .all(|light| light.direction.is_normalized() && radiance_valid(light.radiance))
    }

    /// Analytic environment separate from the HDR image, for estimators
    /// that importance-sample the image independently.
    #[inline]
    pub fn dome(&self, direction: Vec3) -> Vec3 {
        self.ambient + self.studio.map_or(Vec3::ZERO, |s| s.radiance(direction))
    }

    /// Incident radiance for a secondary ray that leaves the scene.
    #[inline]
    pub fn environment(&self, direction: Vec3) -> Vec3 {
        self.dome(direction)
            + self
                .hdri
                .as_ref()
                .map_or(Vec3::ZERO, |h| h.radiance(direction))
    }

    /// Approximate the final reflection from the ambient and studio lights.
    /// Excludes the HDR image and finite lights sampled separately in the tracer.
    #[inline]
    pub fn terminal(&self, material: &Material, normal: Vec3, view: Vec3) -> Vec3 {
        let transmission = material.transmission * (1.0 - material.metallic);
        let mut ambient = self.ambient * material.albedo;
        if transmission > 0.0 {
            let reflected = fresnel(normal.dot(view).clamp(0.0, 1.0), material.base_ior.recip()).0;
            // Approximate a thin pane against the backdrop. The path tracer
            // resolves actual thickness and absorption at exit intersections.
            let mut pane = self.background.lerp(self.ambient, reflected);
            if let Some(film) = material.iridescence.filter(|f| f.active()) {
                let coated =
                    film.dielectric(normal.dot(view), material.base_ior, material.roughness);
                pane = pane.lerp(
                    self.background + (self.ambient - self.background) * coated,
                    film.factor,
                );
            }
            ambient = ambient.lerp(pane, transmission);
        }
        match self.studio {
            Some(studio) if transmission > 0.0 => {
                let pane = Material {
                    albedo: Vec3::ZERO,
                    metallic: 0.0,
                    ..*material
                };
                let reflected = studio.reflection(&pane, normal, view);
                if transmission == 1.0 {
                    return ambient + reflected;
                }
                ambient
                    + studio
                        .reflection(material, normal, view)
                        .lerp(reflected, transmission)
            }
            Some(studio) => ambient + studio.reflection(material, normal, view),
            None => ambient,
        }
    }

    /// Approximate diffuse irradiance by the dome mean, then blend mirror
    /// radiance toward the mean according to roughness.
    #[inline]
    pub fn indirect(&self, material: &Material, normal: Vec3, view: Vec3) -> Vec3 {
        let ambient = self.terminal(material, normal, view);
        let Some(hdri) = &self.hdri else {
            return ambient;
        };
        let dir = (-view).reflect(normal);
        let edge = (1.0 - normal.dot(view).clamp(0.0, 1.0)).powi(5);
        let f = material
            .f0()
            .lerp(Vec3::ONE, edge * (1.0 - material.roughness));
        let diffuse = material.albedo
            * (1. - dielectric(material.base_ior))
            * (1. - edge * (1. - material.roughness))
            * (1.0 - material.metallic)
            * (1.0 - material.transmission);
        let (f, diffuse) =
            material.film_response(normal.dot(view), f, diffuse, 1. - material.transmission);
        let mirror = hdri.radiance(dir);
        let mean = hdri.mean();
        let mut color = diffuse * mean + f * mirror.lerp(mean, material.alpha());
        if material.clearcoat > 0.0 {
            let coat = material.clearcoat * (edge + dielectric(material.coat_ior) * (1.0 - edge));
            color = color.lerp(mirror.lerp(mean, slope(material.coat_roughness)), coat);
        }
        ambient + color
    }

    /// Unoccluded preview at the origin. Use [Self::shade_at] for finite lights.
    #[inline]
    pub fn shade(&self, material: &Material, normal: Vec3, view: Vec3) -> Vec3 {
        self.shade_at(material, Vec3::ZERO, normal, view)
    }

    /// Unoccluded preview at a point in world space. Normal and view are
    /// unit vectors pointing away from the surface.
    #[inline]
    pub fn shade_at(&self, material: &Material, position: Vec3, normal: Vec3, view: Vec3) -> Vec3 {
        let mut rgb = material.emission + self.indirect(material, normal, view);
        for light in self.lights.iter().copied().chain(
            self.punctual
                .iter()
                .filter_map(|l| l.sample(position).map(|(s, _)| s)),
        ) {
            let cosine = normal.dot(light.direction);
            if cosine > 0.0 {
                rgb += material.brdf(normal, view, light.direction) * light.radiance * cosine;
            }
        }
        for area in &self.areas {
            // Two-point Gaussian quadrature on each edge.
            const NODES: [f32; 2] = [0.21132487, 0.7886751];
            for u in NODES {
                for v in NODES {
                    if let Some((dir, _, radiance, pdf)) =
                        area.sample_towards(position, Vec2::new(u, v))
                    {
                        let cosine = normal.dot(dir);
                        if cosine > 0.0 {
                            rgb +=
                                material.brdf(normal, view, dir) * radiance * (0.25 * cosine / pdf);
                        }
                    }
                }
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
            // Only the smooth limit returns bare F0. Rough surfaces also
            // return energy from multiple scattering between facets.
            roughness: 0.0,
            ..plastic
        };
        assert!(plastic.f0().abs_diff_eq(Vec3::splat(0.04), 1e-6));
        assert_eq!(metal.f0(), metal.albedo);
        let normal = Vec3::Y;
        let reflectance = metal.brdf(normal, normal, normal);
        let pdf = metal.specular_pdf(normal, normal, normal);
        assert!((reflectance / pdf).abs_diff_eq(metal.albedo, 1e-6));
        let rough = Material {
            roughness: 1.,
            ..metal
        };
        let weighted =
            rough.brdf(normal, normal, normal) / rough.specular_pdf(normal, normal, normal);
        // E(mu=1, alpha=1) = 1 - ln(2). Red is a perfect reflector,
        // black remains black and the green bounce is attenuated.
        assert!((weighted.x - (1. - std::f32::consts::LN_2).recip()).abs() < 1e-5);
        assert_eq!(weighted.z, 0.);
        assert!(weighted.y > metal.albedo.y && weighted.y < metal.albedo.y * weighted.x);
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

    #[test]
    fn area_preview_uses_world_position_and_emission_side() {
        let mut light = Lighting {
            lights: Vec::new(),
            ambient: Vec3::ZERO,
            areas: vec![AreaLight::new(2.0 * Vec3::Z, Vec3::X, -Vec3::Y, Vec3::ONE)],
            ..Lighting::default()
        };
        let mat = Material::default();
        let near = light.shade_at(&mat, Vec3::ZERO, Vec3::Z, Vec3::Z);
        let far = light.shade_at(&mat, -10.0 * Vec3::Z, Vec3::Z, Vec3::Z);
        assert!(near.x > far.x && far.x > 0.0);
        light.areas[0].v = Vec3::Y;
        assert_eq!(light.shade(&mat, Vec3::Z, Vec3::Z), Vec3::ZERO);
        light.areas[0].v = Vec3::X;
        assert!(!light.is_valid());
    }

    #[test]
    fn preview_adds_image_once_and_preserves_dome_for_mis() {
        let rgb = Vec3::new(0.24, 0.12, 0.08);
        let light = Lighting {
            hdri: Some(Arc::new(Hdri::new(1, 1, vec![rgb]).unwrap())),
            ..Lighting::default()
        };
        assert!(light.is_valid());
        assert!(
            light
                .environment(Vec3::X)
                .abs_diff_eq(light.dome(Vec3::X) + rgb, 1e-6)
        );
        let m = Material {
            albedo: Vec3::ONE,
            metallic: 1.0,
            ..Material::default()
        };
        let n = Vec3::Y;
        assert!(
            light
                .indirect(&m, n, n)
                .abs_diff_eq(light.terminal(&m, n, n) + rgb, 1e-6)
        );
    }
}

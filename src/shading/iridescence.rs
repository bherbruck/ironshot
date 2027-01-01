//! Thin-film interference on the base layer of a glTF surface.

use crate::trace::ThinFilm;
use glam::Vec3;

/// Parameters of a dielectric film on a metal or dielectric substrate.
/// The green channel selects between the two endpoints in nanometers.
/// Reversed endpoints are valid. Uniform films use `maximum_nm`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Iridescence {
    /// Linear mix between the ordinary and coated substrate.
    pub factor: f32,
    /// Refractive index of the film, at least one.
    pub ior: f32,
    pub minimum_nm: f32,
    pub maximum_nm: f32,
}

impl Default for Iridescence {
    fn default() -> Self {
        Self {
            factor: 0.,
            ior: 1.3,
            minimum_nm: 100.,
            maximum_nm: 400.,
        }
    }
}

impl Iridescence {
    pub fn is_valid(self) -> bool {
        (0.0..=1.).contains(&self.factor)
            && self.ior.is_finite()
            && self.ior >= 1.
            && self.minimum_nm.is_finite()
            && self.minimum_nm >= 0.
            && self.maximum_nm.is_finite()
            && self.maximum_nm >= 0.
    }

    pub(crate) fn active(self) -> bool {
        self.factor > 0. && self.maximum_nm > 0. && self.ior > 1.
    }

    // Reuse the CPU coat's polarized Airy response. Preserve the original
    // glTF values on export, even well beyond its coherence range.
    pub(crate) fn dielectric(self, cosine: f32, substrate: f32, roughness: f32) -> Vec3 {
        ThinFilm {
            weight: 1.,
            thickness_nm: self.maximum_nm.min(1e6),
            variation_nm: 0.,
            ior: self.ior.min(1e6),
        }
        .reflectance(cosine, substrate.min(1e6), roughness)
    }

    // glTF conductors supply only RGB normal-incidence reflectance. Infer
    // one real substrate index per channel by inverting the Fresnel ratio.
    pub(super) fn metal(self, cosine: f32, f0: Vec3, roughness: f32) -> Vec3 {
        let mut value = Vec3::ZERO;
        for i in 0..3 {
            let r = f0[i].sqrt().min(0.999999);
            let index = (1. + r) / (1. - r);
            value[i] = self.dielectric(cosine, index, roughness)[i];
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Material;

    #[test]
    fn quarter_wave_matching_layer_suppresses_green_reflection() {
        // A single lossless matching layer with index sqrt(substrate)
        // cancels the reflected waves at normal incidence and lambda/4.
        let ior = 1.5_f32.sqrt();
        let film = Iridescence {
            factor: 1.,
            ior,
            maximum_nm: 550. / (4. * ior),
            ..Default::default()
        };
        let rgb = film.dielectric(1., 1.5, 0.);
        assert!(rgb.y < 0.0003 && rgb.y < rgb.x && rgb.x < rgb.z, "{rgb}");
        assert!(film.dielectric(0.35, 1.5, 0.).y > 0.01);
    }

    #[test]
    fn zero_factor_or_thickness_keeps_the_base_response() {
        for base in [Material::brushed_aluminum(), Material::default()] {
            for film in [
                Iridescence::default(),
                Iridescence {
                    factor: 1.,
                    maximum_nm: 0.,
                    ..Default::default()
                },
            ] {
                let coated = Material {
                    iridescence: Some(film),
                    ..base
                };
                let v = Vec3::new(0.6, 0., 0.8);
                assert_eq!(
                    base.brdf(Vec3::Z, v, Vec3::Z),
                    coated.brdf(Vec3::Z, v, Vec3::Z)
                );
            }
        }
        for invalid in [
            Iridescence {
                maximum_nm: f32::NAN,
                ..Default::default()
            },
            Iridescence {
                minimum_nm: -1.,
                ..Default::default()
            },
            Iridescence {
                ior: f32::INFINITY,
                ..Default::default()
            },
            Iridescence {
                factor: 1.5,
                ..Default::default()
            },
        ] {
            assert!(
                !Material {
                    iridescence: Some(invalid),
                    ..Default::default()
                }
                .is_valid()
            );
        }
    }
}

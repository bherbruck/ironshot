//! Opaque OpenPBR layers for the CPU tracer.
//!
//! A binding augments a textured [Material]. The ordinary material provides
//! base color, metalness, roughness, anisotropy, clear-coat coverage and IORs.
//! The model combines EON diffuse, a tinted F82/Dielectric GGX mixture, a
//! second GGX dielectric layer with optional thin film, and LTC fuzz.
//! See `docs/openpbr.md` for conventions and the supported subset.

mod fuzz;
pub(crate) mod ggx;
mod layers;
pub(crate) mod table;

use super::PreparedScene;
use crate::Material;
use fuzz::Fuzz;
use ggx::Ggx;
use glam::{Mat3, Vec2, Vec3, Vec4, vec4};
pub use layers::ThinFilm;
use std::f32::consts::{FRAC_1_PI, TAU};

/// Extra layer controls for [PreparedScene::with_openpbr]. Colors are
/// linear RGB. Weights, tints and perceptual roughness are in [0, 1].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpenPbr {
    pub base_weight: f32,
    pub base_diffuse_roughness: f32,
    pub specular_weight: f32,
    /// Dielectric Fresnel tint and metallic grazing-angle F82 tint.
    pub specular_color: Vec3,
    /// Round-trip normal-incidence transmission through the coating.
    pub coat_color: Vec3,
    /// Strength of darkening from internal reflections.
    pub coat_darkening: f32,
    /// Signed stretch in [-1, 1] along the base material's tangent.
    pub coat_anisotropy: f32,
    pub thin_film: ThinFilm,
    pub fuzz_weight: f32,
    pub fuzz_color: Vec3,
    pub fuzz_roughness: f32,
}

impl Default for OpenPbr {
    fn default() -> Self {
        Self {
            base_weight: 1.,
            base_diffuse_roughness: 0.,
            specular_weight: 1.,
            specular_color: Vec3::ONE,
            coat_color: Vec3::ONE,
            coat_darkening: 1.,
            coat_anisotropy: 0.,
            thin_film: ThinFilm::default(),
            fuzz_weight: 0.,
            fuzz_color: Vec3::ONE,
            fuzz_roughness: 0.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OpenPbrError {
    #[error("OpenPBR binding requires an existing instance index")]
    Instance,
    #[error("invalid OpenPBR parameters, base material or index of refraction")]
    Parameters,
    #[error("OpenPBR layers require zero transmission and subsurface weight")]
    Surface,
    #[error("thin film requires a positive material clearcoat weight")]
    MissingCoat,
    #[error("expected unit normal and unit outgoing direction above the surface")]
    Direction,
}

impl OpenPbr {
    pub(crate) fn check(self, base: &Material) -> Result<(), OpenPbrError> {
        let unit = |x: f32| (0.0..=1.).contains(&x);
        let tint = |c: Vec3| c.to_array().into_iter().all(unit);
        if !base.is_valid()
            || base.base_ior > 3.
            || base.coat_ior > 3.
            || ![
                self.base_weight,
                self.base_diffuse_roughness,
                self.specular_weight,
                self.coat_darkening,
                self.fuzz_weight,
                self.fuzz_roughness,
            ]
            .into_iter()
            .all(unit)
            || ![self.specular_color, self.coat_color, self.fuzz_color]
                .into_iter()
                .all(tint)
            || !(-1.0..=1.).contains(&self.coat_anisotropy)
            || !self.thin_film.valid()
        {
            return Err(OpenPbrError::Parameters);
        }
        if base.transmission > 0. || base.subsurface > 0. {
            return Err(OpenPbrError::Surface);
        }
        if self.thin_film.weight > 0. && base.clearcoat == 0. {
            return Err(OpenPbrError::MissingCoat);
        }
        Ok(())
    }

    /// Construct the same directional kernel used at a traced surface.
    /// All vectors point away from the surface and have unit length.
    pub fn bsdf(
        self,
        material: &Material,
        normal: Vec3,
        view: Vec3,
    ) -> Result<OpenPbrBsdf, OpenPbrError> {
        self.check(material)?;
        if !normal.is_normalized() || !view.is_normalized() || normal.dot(view) <= 0. {
            return Err(OpenPbrError::Direction);
        }
        Ok(Binding::new(0, self, material).kernel(material, normal, view))
    }
}

pub(crate) struct Binding {
    index: usize,
    finish: OpenPbr,
    pub(crate) coat: Option<Box<CoatProfile>>,
}

pub(crate) struct CoatProfile {
    pub(crate) curve: [Vec3; ggx::NODES],
    pub(crate) internal: Vec3,
}

impl PreparedScene<'_> {
    /// Enable the opaque OpenPBR model on a zero-based scene instance.
    /// Rebinding replaces this finish. Bind before training a guiding cache.
    /// Strand-specific fibre bindings take priority on their instances.
    pub fn with_openpbr(mut self, index: usize, finish: OpenPbr) -> Result<Self, OpenPbrError> {
        let material = &self
            .scene
            .instances
            .get(index)
            .ok_or(OpenPbrError::Instance)?
            .material;
        finish.check(material)?;
        let binding = Binding::new(index, finish, material);
        match self.openpbr.binary_search_by_key(&index, |b| b.index) {
            Ok(i) => self.openpbr[i] = binding,
            Err(i) => self.openpbr.insert(i, binding),
        }
        Ok(self)
    }

    pub(super) fn layered_bsdf(
        &self,
        index: usize,
        material: &Material,
        n: Vec3,
        v: Vec3,
    ) -> Option<OpenPbrBsdf> {
        let i = self
            .openpbr
            .binary_search_by_key(&index, |b| b.index)
            .ok()?;
        Some(self.openpbr[i].kernel(material, n, v))
    }
}

/// Cosine-weighted reflection and full solid-angle mixture density.
/// As in Bloodshot, fuzz belongs to the diffuse pass. Base specular and
/// the outer coating both contribute to the glossy pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct OpenPbrResponse {
    pub diffuse: Vec3,
    pub glossy: Vec3,
    pub pdf: f32,
}

impl OpenPbrResponse {
    #[must_use]
    pub fn value(self) -> Vec3 {
        self.diffuse + self.glossy
    }
}

#[derive(Clone, Copy, Debug)]
pub struct OpenPbrSample {
    pub direction: Vec3,
    /// Cosine-weighted BSDF divided by the complete sampling density.
    pub weight: Vec3,
    pub pdf: f32,
}

#[derive(Debug, Clone, Copy)]
struct Fresnel {
    normal: Vec3,
    slope: Vec3,
    correction: Vec3,
}

impl Fresnel {
    fn project(self, basis: Vec3) -> Vec3 {
        (self.normal * basis.x + self.slope * basis.y - self.correction * basis.z).max(Vec3::ZERO)
    }
}

#[derive(Debug, Clone, Copy)]
struct Coat {
    lobe: Ggx,
    scale: Vec3,
    pass: Vec3,
    color: Vec3,
    film: ThinFilm,
    ior: f32,
    roughness: f32,
    weight: f32,
}

impl Coat {
    fn transmission(self, cosine: f32) -> Vec3 {
        Vec3::ONE.lerp(
            self.pass * layers::coat_path(self.color, self.ior, cosine),
            self.weight,
        )
    }
}

/// Prepared per-view reflection distribution. Sampling and direct
/// evaluation share the same densities and energy compensation.
#[derive(Debug, Clone, Copy)]
pub struct OpenPbrBsdf {
    frame: Mat3,
    view: Vec3,
    base: Ggx,
    fresnel: Fresnel,
    scale: Vec3,
    albedo: Vec3,
    substrate: Vec3,
    roughness: f32,
    coat: Option<Coat>,
    fuzz: Fuzz,
    fuzz_color: Vec3,
    // Coat, base specular, fuzz and rough diffuse probabilities.
    probabilities: Vec4,
}

fn compensate(f0: Vec3, mass: f32) -> Vec3 {
    Vec3::ONE + f0 * ((1. - mass).max(0.) / mass.max(1e-4))
}

impl Binding {
    pub(crate) fn new(index: usize, finish: OpenPbr, mat: &Material) -> Self {
        // The angular basis of the directional-albedo integral depends on
        // the GGX distribution. The samples on the curve depend only on
        // this instance's film and coat, so cache those at binding time.
        let coat = (mat.clearcoat > 0.).then(|| {
            let curve = std::array::from_fn(|i| {
                let mu = i as f32 / (ggx::NODES - 1) as f32;
                finish
                    .thin_film
                    .reflectance(mu, mat.coat_ior, mat.coat_roughness)
            });
            let internal = layers::internal_reflectance(&curve, mat.coat_ior);
            Box::new(CoatProfile { curve, internal })
        });
        Self {
            index,
            finish,
            coat,
        }
    }

    fn kernel(&self, mat: &Material, n: Vec3, view: Vec3) -> OpenPbrBsdf {
        let p = self.finish;
        let c = mat.clearcoat;
        let metal = mat.metallic;
        let (x, y) = Material {
            anisotropy: 1.,
            ..*mat
        }
        .basis(n);
        let frame = Mat3::from_cols(x, y, n);
        let v = frame.transpose() * view;
        // A rough outer interface widens the underlying highlight on
        // both the incoming and outgoing legs of the path.
        let rough = (mat.roughness.powi(4) + 2. * c * mat.coat_roughness.powi(4))
            .min(1.)
            .sqrt()
            .sqrt();
        let (base, energy) = Ggx::new(v, rough, mat.anisotropy);
        let albedo = mat.albedo * p.base_weight;
        let reflect = |ior: f32| ((ior - 1.) / (ior + 1.)).powi(2);
        let bare = reflect(mat.base_ior);
        let r = bare + c * (reflect(mat.base_ior / mat.coat_ior) - bare);
        let dielectric = Fresnel {
            normal: p.specular_color * (r * p.specular_weight),
            slope: p.specular_color * ((1. - r) * p.specular_weight * (25. * r).min(1.)),
            correction: Vec3::ZERO,
        };
        let at_edge = albedo.lerp(Vec3::ONE, (6_f32 / 7.).powi(5));
        let fresnel = Fresnel {
            normal: dielectric.normal.lerp(albedo * p.specular_weight, metal),
            slope: dielectric
                .slope
                .lerp((Vec3::ONE - albedo) * p.specular_weight, metal),
            correction: at_edge * (Vec3::ONE - p.specular_color) * (metal * p.specular_weight),
        };
        let scale = compensate(fresnel.normal, energy.moments.x);
        let spec = (scale * fresnel.project(energy.moments)).min(Vec3::ONE);
        let diel =
            compensate(dielectric.normal, energy.moments.x) * dielectric.project(energy.moments);
        let substrate = ((Vec3::ONE - diel) * (1. - metal)).clamp(Vec3::ZERO, Vec3::ONE - spec);
        let diffuse = albedo * substrate;
        let mut coat_energy = Vec3::ZERO;
        let coat = self.coat.as_ref().map(|profile| {
            let (lobe, e) = Ggx::new(v, mat.coat_roughness, p.coat_anisotropy);
            let boost = compensate(profile.curve[ggx::NODES - 1], e.moments.x);
            let reflectance = (e.project(&profile.curve) * boost).min(Vec3::ONE);
            coat_energy = reflectance * c;
            let dark = layers::darkening(
                p.coat_color,
                profile.internal,
                spec + diffuse,
                p.coat_darkening,
            );
            let pass = (Vec3::ONE - reflectance)
                * dark
                * layers::coat_path(p.coat_color, mat.coat_ior, v.z);
            Coat {
                lobe,
                pass,
                color: p.coat_color,
                scale: boost * c,
                film: p.thin_film,
                roughness: mat.coat_roughness,
                ior: mat.coat_ior,
                weight: c,
            }
        });
        let fuzz = Fuzz::new(v, p.fuzz_roughness, p.fuzz_weight);
        let lower = 1. - fuzz.coverage;
        let under = lower * coat.map_or(Vec3::ONE, |c| c.transmission(2. / 3.));
        let fuzz_color = p.fuzz_color * fuzz.coverage;
        // Mixture selection follows directional energy, with a small floor
        // for active lobes to retain support near grazing angles.
        let importance = |color: Vec3| {
            let e = color.max_element();
            if e > 0. { e.max(0.005) } else { 0. }
        };
        let weights = vec4(
            importance(coat_energy * lower),
            importance(spec * under),
            importance(fuzz_color),
            importance(diffuse * under),
        );
        let probabilities = if weights.element_sum() > 0. {
            weights / weights.element_sum()
        } else {
            Vec4::W
        };
        OpenPbrBsdf {
            frame,
            view: v,
            base,
            fresnel,
            scale,
            albedo,
            substrate,
            roughness: p.base_diffuse_roughness,
            coat,
            fuzz,
            fuzz_color,
            probabilities,
        }
    }
}

impl OpenPbrBsdf {
    /// Evaluate a unit world-space direction towards an incident light.
    #[must_use]
    pub fn evaluate(&self, direction: Vec3) -> OpenPbrResponse {
        let v = self.view;
        let l = self.frame.transpose() * direction;
        if l.z <= 0. {
            return OpenPbrResponse::default();
        }
        let half = (v + l).normalize();
        let mu = v.dot(half).clamp(0., 1.);
        let (base_pdf, base_kernel) = self.base.response(half, l);
        let mut glossy = self.fresnel.project(ggx::basis(mu)) * self.scale * base_kernel;
        let mut diffuse = layers::diffuse(self.albedo, self.roughness, v, l) * self.substrate;
        let mut coat_pdf = 0.;
        if let Some(coat) = self.coat {
            let (pdf, kernel) = coat.lobe.response(half, l);
            coat_pdf = pdf;
            let reflection = coat.film.reflectance(mu, coat.ior, coat.roughness);
            let transmission = coat.transmission(l.z);
            glossy = glossy * transmission + coat.scale * reflection * kernel;
            diffuse *= transmission;
        }
        let fuzz_pdf = self.fuzz.pdf(l);
        let pdf = self
            .probabilities
            .dot(vec4(coat_pdf, base_pdf, fuzz_pdf, l.z * FRAC_1_PI));
        let lower = 1. - self.fuzz.coverage;
        OpenPbrResponse {
            diffuse: diffuse * lower + self.fuzz_color * fuzz_pdf,
            glossy: glossy * lower,
            pdf,
        }
    }

    /// Three independent variates in [0,1). A visible microfacet may
    /// reflect below the horizon. Such samples return None and contribute
    /// zero. Resampling them would bias the estimator.
    #[must_use]
    pub fn sample(&self, u: Vec3) -> Option<OpenPbrSample> {
        if !u.is_finite() || u.min_element() < 0. || u.max_element() >= 1. {
            return None;
        }
        let weights = self.probabilities;
        let disk = Vec2::from_angle(TAU * u.y) * u.z.sqrt();
        let l = if u.x < weights.x {
            self.coat?.lobe.sample(self.view, disk)
        } else if u.x < weights.x + weights.y {
            self.base.sample(self.view, disk)
        } else {
            let cosine = disk.extend((1. - u.z).sqrt());
            if u.x < weights.x + weights.y + weights.z {
                self.fuzz.sample(cosine)
            } else {
                cosine
            }
        };
        if l.z <= 0. {
            return None;
        }
        let direction = self.frame * l;
        let response = self.evaluate(direction);
        (response.pdf > 0. && response.pdf.is_finite()).then(|| OpenPbrSample {
            direction,
            weight: response.value() / response.pdf,
            pdf: response.pdf,
        })
    }
}

//! Dielectric interface transport for nested, closed, consistently wound meshes.
//! The outermost medium is air. Absorption is measured per scene unit.

use super::sampling::{Sample, visible};
use crate::Material;
use glam::{Vec2, Vec3};

#[derive(Clone, Copy)]
struct Medium {
    ior: f32,
    absorption: Vec3,
    scattering: f32,
    phase_g: f32,
}

impl From<&Material> for Medium {
    fn from(mat: &Material) -> Self {
        Self {
            ior: mat.base_ior,
            absorption: mat.absorption,
            scattering: mat.scattering,
            phase_g: mat.phase_g,
        }
    }
}

// A single solid requires no heap allocation. Only nested shells spill.
#[derive(Default)]
pub(super) struct Media {
    current: Option<Medium>,
    outer: Vec<Medium>,
}

pub(super) struct Event {
    pub direction: Vec3,
    pub factor: f32,
    pub transmitted: bool,
    pub eta: f32,
}

impl Media {
    pub fn enter(&mut self, material: &Material) {
        if let Some(previous) = self.current.replace(material.into()) {
            self.outer.push(previous);
        }
    }

    /// Sample the distance to the next scattering event. Beer absorption
    /// is integrated separately along the actual distance travelled.
    pub fn free_flight(&self, sample: Sample, dim: usize) -> f32 {
        match self.current {
            Some(m) if m.scattering > 0.0 => -sample.draw(dim).ln() / m.scattering,
            _ => f32::INFINITY,
        }
    }

    /// Invert the Henyey–Greenstein CDF about the incident direction.
    /// The phase function cancels its sampling density exactly.
    pub fn scatter(&self, forward: Vec3, uv: Vec2) -> Vec3 {
        let g = self.current.map_or(0.0, |m| f64::from(m.phase_g));
        let u = f64::from(uv.x);
        let cos = if g.abs() < 1e-6 {
            2.0 * u - 1.0
        } else {
            let ratio = (1.0 - g * g) / (1.0 - g + 2.0 * g * u);
            (1.0 + g * g - ratio * ratio) / (2.0 * g)
        }
        .clamp(-1.0, 1.0) as f32;
        let ring = Vec2::from_angle(std::f32::consts::TAU * uv.y) * (1.0 - cos * cos).sqrt();
        let (x, y) = forward.any_orthonormal_pair();
        forward * cos + x * ring.x + y * ring.y
    }

    /// Henyey–Greenstein density per steradian. Keep the denominator
    /// positive and well conditioned near either pole for strongly
    /// forward or backward scattering.
    pub fn phase_pdf(&self, cosine: f32) -> f32 {
        let g = self.current.map_or(0.0, |m| m.phase_g);
        let axis = if g < 0.0 { -cosine } else { cosine };
        let g = g.abs();
        let d = (1.0 - g).powi(2) + 2.0 * g * (1.0 - axis.clamp(-1.0, 1.0));
        (1.0 - g) * (1.0 + g) / (4.0 * std::f32::consts::PI * d * d.sqrt())
    }

    pub fn attenuation(&self, distance: f32) -> Vec3 {
        match self.current {
            None => Vec3::ONE,
            Some(m) => (-m.absorption * distance).exp(),
        }
    }

    pub fn inside(&self) -> bool {
        self.current.is_some()
    }

    /// Explicit light connections have no sampled free flight. Include
    /// both absorption and the probability of reaching the light unscattered.
    pub fn unscattered(&self, distance: f32) -> Vec3 {
        self.current.map_or(Vec3::ONE, |m| {
            (-(m.absorption + Vec3::splat(m.scattering)) * distance).exp()
        })
    }

    pub fn eta(&self, mat: &Material, entering: bool) -> f32 {
        let outer = self.current.map_or(1.0, |m| m.ior);
        if entering {
            outer / mat.base_ior
        } else {
            let inside = self.current.map_or(mat.base_ior, |m| m.ior);
            let below = self.outer.last().map_or(1.0, |m| m.ior);
            inside / below
        }
    }

    /// Sample a visible microfacet, then choose reflection or transmission
    /// using the exact dielectric Fresnel coefficient. The normal PDF and
    /// refraction Jacobian cancel in the throughput, leaving Smith masking
    /// on the outgoing side and the radiance-mode eta ratio.
    pub fn cross(
        &mut self,
        mat: &Material,
        normal: Vec3,
        view: Vec3,
        entering: bool,
        sample: Sample,
        dim: usize,
    ) -> Option<Event> {
        let eta = self.eta(mat, entering);
        let (x, y) = mat.basis(normal);
        let v = Vec3::new(view.dot(x), view.dot(y), view.dot(normal));
        if v.z <= 0.0 {
            return None;
        }
        let slopes = mat.slopes();
        let smooth = mat.roughness == 0.0 || eta == 1.0;
        let h = if smooth {
            Vec3::Z
        } else {
            visible(v, slopes, sample.disk(dim))
        };
        let cos_in = v.dot(h).clamp(0.0, 1.0);
        let (reflectance, cos_out) = fresnel(cos_in, eta);
        let transmitted = sample.draw(dim + 2) >= reflectance;
        let l = if transmitted {
            -eta * v + (eta * cos_in - cos_out) * h
        } else {
            (-v).reflect(h)
        };
        if (transmitted && l.z >= 0.0) || (!transmitted && l.z <= 0.0) {
            return None;
        }
        let masking = if smooth { 1.0 } else { smith(l, slopes) };
        let factor = if transmitted {
            if entering {
                self.enter(mat);
            } else {
                self.current = self.outer.pop();
            }
            masking * eta * eta
        } else {
            masking
        };
        Some(Event {
            direction: (x * l.x + y * l.y + normal * l.z).normalize(),
            factor,
            transmitted,
            eta,
        })
    }
}

/// Reflection response times cosine, and the matching visible-normal PDF.
pub(super) fn reflection(mat: &Material, n: Vec3, view: Vec3, dir: Vec3, eta: f32) -> (Vec3, f32) {
    let h = (view + dir).normalize_or_zero();
    let f = fresnel(view.dot(h).clamp(0.0, 1.0), eta).0;
    let pdf = f * mat.specular_pdf(n, view, dir);
    let (x, y) = mat.basis(n);
    let local = Vec3::new(dir.dot(x), dir.dot(y), dir.dot(n));
    (Vec3::splat(pdf * smith(local, mat.slopes())), pdf)
}

fn smith(w: Vec3, slopes: Vec2) -> f32 {
    let projected = w.truncate() * slopes;
    let z = w.z.abs();
    2.0 * z / (z + (z * z + projected.length_squared()).sqrt())
}

fn fresnel(cos_in: f32, eta: f32) -> (f32, f32) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_function_recovers_mean_cosine() {
        for phase_g in [-0.7, 0.0, 0.85] {
            let mut media = Media::default();
            media.enter(&Material {
                phase_g,
                scattering: 1.0,
                ..Material::glass()
            });
            let mut sum = 0.0;
            for i in 0..1024 {
                let direction = media.scatter(Vec3::Z, Sample::new(11, 68, i).pair(4));
                assert!(direction.is_normalized());
                sum += direction.z;
            }
            assert!((sum / 1024.0 - phase_g).abs() < 0.005);
        }
    }

    #[test]
    fn normal_incidence_and_total_internal_reflection() {
        assert!((fresnel(1.0, 1.0 / 1.5).0 - 0.04).abs() < 1e-6);
        assert_eq!(fresnel(0.5, 1.5), (1.0, 0.0));
        assert_eq!(fresnel(0.0, 1.0), (0.0, 0.0));
    }

    #[test]
    fn parallel_slab_restores_slope_and_radiance() {
        let material = Material {
            transmission: 1.0,
            roughness: 0.0,
            ..Material::default()
        };
        let mut media = Media::default();
        let input = Vec3::new(0.6, 0.0, 0.8);
        let sample = (0..32)
            .map(|i| Sample::new(4, 9, i))
            .find(|s| s.draw(10) > 0.5)
            .unwrap();
        let entry = media
            .cross(&material, Vec3::Z, input, true, sample, 8)
            .unwrap();
        assert!(entry.transmitted && media.inside());
        assert!((entry.direction.x + 0.4).abs() < 1e-5);
        let exit = media
            .cross(&material, Vec3::Z, -entry.direction, false, sample, 8)
            .unwrap();
        assert!(exit.transmitted && !media.inside());
        assert!(exit.direction.abs_diff_eq(-input, 1e-5));
        assert!((exit.factor * entry.factor - 1.0).abs() < 1e-5);
    }
}

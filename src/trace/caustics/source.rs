//! Accept a ray only when its first hit is its chosen part, so
//! overlapping glass projections never count the same beam twice.
use super::{Ray, Sample};
use crate::{Scene, shading::AreaLight};
use glam::Vec3;
use std::f32::consts::TAU;

enum Beam {
    Parallel {
        center: Vec3,
        u: Vec3,
        v: Vec3,
        direction: Vec3,
        flux: Vec3,
    },
    Cone {
        light: AreaLight,
        center: Vec3,
        radius: f32,
    },
}
struct Target {
    instance: usize,
    beam: Beam,
    cumulative: f64,
    mass: f64,
}
#[derive(Default)]
pub(super) struct Sources {
    targets: Vec<Target>,
    total: f64,
    pub footprint: f32,
}

impl Sources {
    pub fn new(scene: &Scene) -> Self {
        let mut sources = Self::default();
        let Some((lo, hi)) = scene.bounds() else {
            return sources;
        };
        let middle = (lo + hi) * 0.5;
        let half = (hi - lo) * 0.5;
        for (id, part) in scene.instances.iter().enumerate() {
            if !part.visible || part.material.transmission <= 0.0 || part.material.metallic >= 1.0 {
                continue;
            }
            let (lo, hi) = part.mesh.bounds();
            let center = part.transform.transform_point3((lo + hi) * 0.5);
            let extent = (hi - lo) * 0.5;
            let projected = |axis: Vec3| {
                let local = (part.transform.transpose() * axis.extend(0.0)).truncate();
                local.abs().dot(extent)
            };
            let radius = part.transform.abs().transform_vector3(extent).length();
            if !radius.is_normal() {
                continue;
            }
            sources.footprint += radius * radius;

            for light in &scene.lighting.lights {
                let w = light.direction;
                let (x, y) = w.any_orthonormal_pair();
                let width = 2.0 * projected(x);
                let height = 2.0 * projected(y);
                // Begin above the entire scene, including potential blockers.
                let depth = (middle - center).dot(w) + half.dot(w.abs()) + radius * 0.01;
                let flux = light.radiance * (width * height);
                sources.push(
                    id,
                    flux,
                    Beam::Parallel {
                        center: center + w * depth,
                        u: x * width,
                        v: y * height,
                        direction: -w,
                        flux,
                    },
                );
            }
            for &light in &scene.lighting.areas {
                let delta = center - light.center;
                let cosine = light.normal().dot(delta.normalize_or_zero());
                if !light.two_sided && light.normal().dot(delta) + radius <= 0.0 {
                    continue;
                }
                let angle = TAU * cone_width(radius, delta.length_squared());
                let estimate = light.radiance * (angle * light.area() * cosine.abs().max(0.1));
                sources.push(
                    id,
                    estimate,
                    Beam::Cone {
                        light,
                        center,
                        radius,
                    },
                );
            }
        }
        sources
    }

    fn push(&mut self, instance: usize, energy: Vec3, beam: Beam) {
        let mass = f64::from(energy.dot(Vec3::new(0.2126, 0.7152, 0.0722)));
        if !mass.is_finite() || mass <= 0.0 {
            return;
        }
        self.total += mass;
        self.targets.push(Target {
            instance,
            beam,
            cumulative: self.total,
            mass,
        });
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn emit(&self, sample: Sample, photons: u32) -> Option<(usize, Ray, Vec3)> {
        let choice = f64::from(sample.draw(2)) * self.total;
        let target = self
            .targets
            .get(self.targets.partition_point(|p| p.cumulative <= choice))?;
        let (ray, flux) = match target.beam {
            Beam::Parallel {
                center,
                u,
                v,
                direction,
                flux,
            } => {
                let point = center + u * (sample.draw(0) - 0.5) + v * (sample.draw(1) - 0.5);
                (Ray::new(point, direction), flux)
            }
            Beam::Cone {
                light,
                center,
                radius,
            } => {
                let point = light.point(sample.pair(0));
                let delta = center - point;
                let axis = delta.try_normalize().unwrap_or_else(|| light.normal());
                let cap = cone_width(radius, delta.length_squared());
                let height = cap * sample.draw(3);
                let radial = (height * (2.0 - height)).sqrt();
                let (sin, cos) = (TAU * sample.draw(4)).sin_cos();
                let (x, y) = axis.any_orthonormal_pair();
                let direction = (axis * (1.0 - height) + radial * (x * cos + y * sin)).normalize();
                let mut cosine = direction.dot(light.normal());
                if light.two_sided {
                    cosine = cosine.abs();
                }
                if cosine <= 0.0 {
                    return None;
                }
                let flux = light.radiance * (cosine * light.area() * TAU * cap);
                (Ray::new(point, direction), flux)
            }
        };
        // Divide by launched paths, including misses and occluded beams.
        let inv_probability = (self.total / (target.mass * f64::from(photons))) as f32;
        Some((target.instance, ray, flux * inv_probability))
    }
}

// Rationalized 1 - cos(theta_max) for precision on distant lights.
fn cone_width(radius: f32, distance_sq: f32) -> f32 {
    if distance_sq <= radius * radius {
        return 2.0;
    }
    let sin2 = radius * radius / distance_sq;
    sin2 / (1.0 + (1.0 - sin2).sqrt())
}

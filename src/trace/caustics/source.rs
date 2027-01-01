//! Accept a ray only when its first hit is its chosen part, so
//! overlapping glass projections never count the same beam twice.
use super::super::{emitters::luminance, passes::LightSource};
use super::{PreparedScene, Ray, Sample};
use crate::shading::{AreaLight, PunctualLight};
use glam::{Vec2, Vec3};
use std::f32::consts::{PI, TAU};

enum Beam {
    Point {
        index: usize,
        light: PunctualLight,
        center: Vec3,
        radius: f32,
    },
    Parallel {
        index: usize,
        center: Vec3,
        u: Vec3,
        v: Vec3,
        direction: Vec3,
        flux: Vec3,
    },
    Card {
        index: usize,
        light: AreaLight,
        cap: f32,
        center: Vec3,
        radius: f32,
    },
    Mesh {
        center: Vec3,
        radius: f32,
    },
}
pub(super) struct Launch {
    pub source: LightSource,
    pub target: usize,
    pub ray: Ray,
    pub flux: Vec3,
    pub point: Option<PunctualLight>,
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
    pub fn new(prepared: &PreparedScene<'_>) -> Self {
        let scene = prepared.scene;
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

            for (index, light) in scene.lighting.lights.iter().enumerate() {
                let w = light.direction;
                let (x, y) = w.any_orthonormal_pair();
                let width = 2.0 * projected(x);
                let height = 2.0 * projected(y);
                // Begin above the entire scene, including potential blockers.
                let depth = (middle - center).dot(w) + half.dot(w.abs()) + radius * 0.01;
                let flux = light.radiance * (width * height);
                sources.push(
                    id,
                    luminance(flux),
                    Beam::Parallel {
                        index,
                        center: center + w * depth,
                        u: x * width,
                        v: y * height,
                        direction: -w,
                        flux,
                    },
                );
            }
            for (index, &light) in scene.lighting.punctual.iter().enumerate() {
                let delta = center - light.position;
                if light
                    .range
                    .is_some_and(|range| delta.length() - radius >= range)
                {
                    continue;
                }
                let angle = TAU * cone_width(radius, delta.length_squared());
                sources.push(
                    id,
                    luminance(light.intensity) * f64::from(angle),
                    Beam::Point {
                        index,
                        light,
                        center,
                        radius,
                    },
                );
            }
            for (index, &light) in scene.lighting.areas.iter().enumerate() {
                let delta = center - light.center;
                let cosine = light.normal().dot(delta.normalize_or_zero()).abs();
                if !light.two_sided && light.normal().dot(delta) + radius <= 0.0 {
                    continue;
                }
                let angle = TAU * cone_width(radius, delta.length_squared());
                // Only the launch budget depends on this estimate. Retain a
                // nonzero chance for grazing targets lit by the card's edge.
                let measure = if light.spread < PI {
                    let projected = angle * cosine.max(0.1);
                    (projected * light.spread_gain(cosine).max(0.1)).min(PI) * light.area()
                } else {
                    angle * light.area() * cosine.max(0.1)
                };
                let estimate = light.radiance * measure;
                // 1 - cos(spread/2), evaluated accurately for tight beams.
                let cap = 2.0 * (0.25 * light.spread).sin().powi(2);
                sources.push(
                    id,
                    luminance(estimate),
                    Beam::Card {
                        index,
                        light,
                        cap,
                        center,
                        radius,
                    },
                );
            }
            if !prepared.emitters.is_empty() {
                // Estimate the projected solid angle over a few strata of
                // the power CDF. This only allocates launches among targets.
                // The photon itself uses the exact sampled area and cone PDFs.
                let mut angle = 0.0;
                for i in 0..8 {
                    let choice = (i as f32 + 0.5) / 8.0;
                    if let Some(p) =
                        prepared
                            .emitters
                            .point(scene, center, choice, Vec2::splat(0.5))
                    {
                        let cosine = p.normal.dot(p.position.normalize_or_zero()).abs();
                        angle += cone_width(radius, p.position.length_squared()) * cosine.max(0.1);
                    }
                }
                let estimate = prepared.emitters.power() * f64::from(TAU * angle / 8.0);
                sources.push(id, estimate, Beam::Mesh { center, radius });
            }
        }
        sources
    }

    fn push(&mut self, instance: usize, mass: f64, beam: Beam) {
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

    pub fn emit(
        &self,
        prepared: &PreparedScene<'_>,
        sample: Sample,
        photons: u32,
    ) -> Option<Launch> {
        let choice = f64::from(sample.draw(2)) * self.total;
        let target = self
            .targets
            .get(self.targets.partition_point(|p| p.cumulative <= choice))?;
        let mut punctual = None;
        let (ray, flux, source) = match target.beam {
            Beam::Point {
                index,
                light,
                center,
                radius,
            } => {
                let (direction, angle) = cone(center - light.position, radius, Vec3::Z, sample);
                // Evaluate the spot falloff and finite range once the
                // distance to the first glass boundary is known.
                punctual = Some(light);
                (
                    Ray::new(light.position, direction),
                    Vec3::splat(angle),
                    LightSource::Punctual(index),
                )
            }
            Beam::Parallel {
                index,
                center,
                u,
                v,
                direction,
                flux,
            } => {
                let point = center + u * (sample.draw(0) - 0.5) + v * (sample.draw(1) - 0.5);
                (
                    Ray::new(point, direction),
                    flux,
                    LightSource::Directional(index),
                )
            }
            Beam::Card {
                index,
                light,
                cap,
                center,
                radius,
            } => {
                let point = light.point(sample.pair(0));
                let normal = light.normal();
                let delta = center - point;
                let target_cap = cone_width(radius, delta.length_squared());
                let axial = normal.dot(delta);
                let both = light.two_sided && axial.abs() < radius;
                let sides = if both { 2.0 } else { 1.0 };
                // Every useful path lies in both the target's solid angle
                // and an emission cone. Sample the smaller support and reject
                // misses, retaining the unconditioned inverse density.
                let (direction, angle) = if light.spread < PI && cap * sides < target_cap {
                    let back = if both {
                        sample.draw(5) < 0.5
                    } else {
                        light.two_sided && axial < 0.0
                    };
                    let axis = if back { -normal } else { normal };
                    (cap_direction(axis, cap, sample), TAU * cap * sides)
                } else {
                    let axis = delta.try_normalize().unwrap_or(normal);
                    (cap_direction(axis, target_cap, sample), TAU * target_cap)
                };
                let emission = light.emission(direction);
                if emission.max_element() <= 0.0 {
                    return None;
                }
                let projected_angle = angle * direction.dot(normal).abs();
                let flux = if light.spread < PI {
                    // Cancel the narrow beam's peak before scaling by area.
                    emission * projected_angle * light.area()
                } else {
                    emission * light.area() * projected_angle
                };
                (Ray::new(point, direction), flux, LightSource::Area(index))
            }
            Beam::Mesh { center, radius } => {
                let p = prepared.emitters.point(
                    prepared.scene,
                    Vec3::ZERO,
                    sample.draw(5),
                    sample.pair(0),
                )?;
                let (direction, angle) = cone(center - p.position, radius, p.normal, sample);
                let facing = direction.dot(p.normal);
                if facing == 0.0 {
                    return None;
                }
                // Offset from the actual emitting surface on the launch side.
                let bias = (p.position.abs().max_element() + radius) * 8.0 * f32::EPSILON;
                let point = p.position + p.normal * (facing.signum() * bias);
                let flux = p.radiance * p.area_pdf.recip() as f32 * (facing.abs() * angle);
                let source = LightSource::Mesh(prepared.scene.instances[p.key.0].id);
                (Ray::new(point, direction), flux, source)
            }
        };
        // Divide by launched paths, including misses and occluded beams.
        let inv_probability = (self.total / (target.mass * f64::from(photons))) as f32;
        Some(Launch {
            source,
            target: target.instance,
            ray,
            flux: flux * inv_probability,
            point: punctual,
        })
    }
}

fn cone(delta: Vec3, radius: f32, fallback: Vec3, sample: Sample) -> (Vec3, f32) {
    let axis = delta.try_normalize().unwrap_or(fallback);
    let cap = cone_width(radius, delta.length_squared());
    (cap_direction(axis, cap, sample), TAU * cap)
}

fn cap_direction(axis: Vec3, cap: f32, sample: Sample) -> Vec3 {
    let height = cap * sample.draw(3);
    let radial = (height * (2.0 - height)).sqrt();
    let (sin, cos) = (TAU * sample.draw(4)).sin_cos();
    let (x, y) = axis.any_orthonormal_pair();
    (axis * (1.0 - height) + radial * (x * cos + y * sin)).normalize()
}

// Rationalized 1 - cos(theta_max) for precision on distant lights.
fn cone_width(radius: f32, distance_sq: f32) -> f32 {
    if distance_sq <= radius * radius {
        return 2.0;
    }
    let sin2 = radius * radius / distance_sq;
    sin2 / (1.0 + (1.0 - sin2).sqrt())
}

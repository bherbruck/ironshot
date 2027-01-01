//! Focused photon emission for refractive caustics. A balanced point tree
//! stores first diffuse hits. Querying it does not depend on camera order.

#[cfg(feature = "gpu")]
mod packed;
mod source;
use super::passes::LightSource;
use super::{Emitters, PreparedScene, Ray, Sample, dielectric::Media, dispersion::PhotonSpectrum};
use crate::{Material, Scene};
use glam::Vec3;
use rayon::prelude::*;
use source::{Launch, Sources};
use std::f32::consts::PI;

/// Opt-in forward transport through closed glass objects from directional
/// lights, point lights, spot lights, cards and meshes. HDR environments continue
/// to use the ordinary camera path estimator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Caustics {
    /// Total launch budget across all sources and parts. Zero disables.
    pub photons: u32,
    /// Kernel radius in scene units. Zero estimates a radius from the
    /// size of the transmissive parts and the photon budget.
    pub radius: f32,
    /// Maximum dielectric interactions per photon, including internal
    /// reflections. A closed shell requires at least two.
    pub max_interfaces: u8,
}

impl Default for Caustics {
    fn default() -> Self {
        Self {
            photons: 65_536,
            radius: 0.0,
            max_interfaces: 12,
        }
    }
}

struct Photon {
    source: LightSource,
    position: Vec3,
    normal: Vec3,
    incoming: Vec3,
    flux: Vec3,
    instance: usize,
    axis: usize,
}

pub(super) struct Receiver<'a> {
    pub layered: Option<&'a super::OpenPbrBsdf>,
    pub instance: usize,
    pub position: Vec3,
    pub geometric: Vec3,
    pub normal: Vec3,
    pub view: Vec3,
}

pub(super) struct PhotonMap {
    pub options: Caustics,
    points: Vec<Photon>,
    lo: Vec3,
    hi: Vec3,
    radius: f32,
    pub max_interfaces: u8,
}

impl<'s> Sources<'s> {
    fn prepare(scene: &'s Scene, emitters: &'s Emitters, options: Caustics) -> Option<(Self, f32)> {
        if options.photons == 0
            || options.max_interfaces < 2
            || options.radius < 0.0
            || !options.radius.is_finite()
        {
            return None;
        }
        let sources = Self::new(scene, emitters);
        if sources.is_empty() {
            return None;
        }
        let radius = if options.radius > 0.0 {
            options.radius
        } else {
            // Aim for tens of photons on an unfocused patch. A giant
            // ground plane must not increase the footprint of a small lens.
            sources.footprint.sqrt() * (5.0 / (options.photons as f32).sqrt()).min(0.2)
        };
        (radius * radius).is_normal().then_some((sources, radius))
    }

    fn launch(&self, seed: u32, photons: u32, index: u32) -> Option<(Sample, Launch)> {
        // Independently scramble each complete 1024-point Sobol block.
        let sample = Sample::new((index / 1024) as usize, seed ^ 0x62e2_49c1, index % 1024);
        Some((sample, self.emit(sample, photons)?))
    }
}

impl PreparedScene<'_> {
    /// Trace a reusable light pass before rendering. Smaller kernels sharpen
    /// highlights but increase variance. Increase the launch budget first.
    /// The kernel is a finite-radius density estimate, so it can smooth
    /// sharp edges. Scattering events remove photons from this ballistic pass.
    #[must_use]
    pub fn with_caustics(mut self, options: Caustics) -> Self {
        self.caustics = PhotonMap::build(&self, options).map(Box::new);
        self
    }

    /// Number of launched photons that reached an eligible receiver.
    pub fn caustic_photons(&self) -> usize {
        self.caustics.as_ref().map_or(0, |map| map.points.len())
    }

    /// Effective density kernel radius in world units, when active.
    pub fn caustic_radius(&self) -> Option<f32> {
        self.caustics.as_ref().map(|map| map.radius)
    }

    fn photon(&self, sources: &Sources<'_>, options: Caustics, index: u32) -> Option<Photon> {
        let (sample, launch) = sources.launch(self.settings.seed, options.photons, index)?;
        let Launch {
            source,
            target,
            mut ray,
            mut flux,
            point,
        } = launch;
        let mut media = Media::default();
        let mut spectrum = PhotonSpectrum::default();
        for depth in 0..=options.max_interfaces {
            let hit = self
                .bvh
                .continuation(self.scene, &ray, sample, u32::from(depth))?;
            if depth == 0 && (hit.instance != target || !hit.front_face) {
                return None;
            }
            let incoming = -ray.direction;
            let position = ray.origin + hit.distance * ray.direction;
            if depth == 0
                && let Some(light) = point
            {
                let (beam, distance) = light.sample(position)?;
                // Photon density supplies inverse-square falloff naturally.
                flux *= beam.radiance * distance.powi(2);
            }
            let smooth = self.bvh.smooth_normal(self.scene, &hit, incoming);
            let (mut mat, mapped) =
                self.scene.instances[hit.instance].surface(hit.face, hit.weights, smooth);
            let glass = mat.transmission * (1.0 - mat.metallic);
            flux *= media.unscattered(hit.distance);
            if !self.volumes.is_empty() {
                // A parallel beam starts just outside the mesh bounds.
                // An upstream cloud can lie anywhere beyond that plane.
                flux *= if depth == 0 && matches!(source, LightSource::Directional(_)) {
                    self.grid_transmission(&Ray::new(position, incoming), 0., f32::INFINITY, true)
                } else {
                    self.grid_transmission(&ray, 0., hit.distance, true)
                };
            }
            if glass == 0.0 {
                return (depth >= 2
                    && !media.inside()
                    && mat.metallic < 1.0
                    && flux.is_finite()
                    && flux.max_element() > 0.0)
                    .then_some(Photon {
                        source,
                        position,
                        normal: hit.normal,
                        incoming,
                        flux,
                        instance: hit.instance,
                        axis: 0,
                    });
            }
            if depth == options.max_interfaces {
                break;
            }
            let normal = if mapped.dot(incoming) > 0.0 && mapped.dot(hit.normal) > 0.0 {
                mapped
            } else {
                hit.normal
            };
            let inside = media.inside();
            spectrum.tune(&mut mat, &mut flux, sample);
            let event = media.cross(
                &mat,
                normal,
                incoming,
                hit.front_face,
                sample,
                6 + 3 * usize::from(depth),
            )?;
            // Exterior reflections belong to camera paths. Internal reflections
            // including total internal reflection remain part of this chain.
            let sign = if event.transmitted { -1.0 } else { 1.0 };
            if (!inside && !event.transmitted) || sign * event.direction.dot(hit.normal) <= 0.0 {
                break;
            }
            // Light transport carries flux. Remove the eta-squared radiance
            // conversion applied by the shared camera BSDF.
            let factor = if event.transmitted {
                event.factor / (event.eta * event.eta)
            } else {
                event.factor
            };
            flux *= glass * factor;
            let epsilon = (position.abs().max_element() + hit.distance) * 8.0 * f32::EPSILON;
            ray = Ray::new(position + hit.normal * (sign * epsilon), event.direction);
        }
        None
    }
}

impl PhotonMap {
    fn build(scene: &PreparedScene<'_>, options: Caustics) -> Option<Self> {
        let (sources, radius) = Sources::prepare(scene.scene, &scene.emitters, options)?;
        let mut points: Vec<_> = (0..options.photons)
            .into_par_iter()
            .filter_map(|index| scene.photon(&sources, options, index))
            .collect();
        if points.is_empty() {
            return None;
        }
        let (lo, hi) = partition(&mut points);
        Some(Self {
            options,
            points,
            lo: lo - Vec3::splat(radius),
            hi: hi + Vec3::splat(radius),
            radius,
            max_interfaces: options.max_interfaces,
        })
    }

    /// Normalized Epanechnikov disk kernel. Photon density already accounts
    /// for the receiver cosine. Multiplying by it again would darken slopes.
    /// Accumulate the requested glossy subset in the same neighbourhood.
    pub fn radiance(
        &self,
        receiver: &Receiver<'_>,
        mat: &Material,
        split: bool,
        mut record: impl FnMut(LightSource, Vec3),
    ) -> (Vec3, Vec3) {
        let Receiver {
            layered,
            instance,
            position: p,
            geometric,
            normal,
            view,
        } = *receiver;
        if p.cmplt(self.lo).any() || p.cmpgt(self.hi).any() {
            return (Vec3::ZERO, Vec3::ZERO);
        }
        let r2 = self.radius * self.radius;
        let normalization = 2.0 / (PI * r2);
        let mut sum = Vec3::ZERO;
        let mut gloss = Vec3::ZERO;
        visit(&self.points, p, self.radius, &mut |point| {
            if point.instance != instance {
                return;
            }
            let delta = point.position - p;
            let d2 = delta.length_squared();
            if d2 >= r2
                || point.normal.dot(geometric) < 0.8
                || delta.dot(geometric).abs() > 0.1 * self.radius
            {
                return;
            }
            let falloff = 1.0 - d2 / r2;
            let response = if let Some(layers) = layered {
                let cosine = normal.dot(point.incoming);
                if cosine <= 0. {
                    return;
                }
                let r = layers.evaluate(point.incoming);
                if split {
                    gloss += point.flux * (r.glossy / cosine) * falloff;
                }
                r.value() / cosine
            } else {
                if split {
                    let glossy = Material {
                        transmission: 1.,
                        ..*mat
                    };
                    gloss += point.flux * glossy.brdf(normal, view, point.incoming) * falloff;
                }
                mat.brdf(normal, view, point.incoming)
            };
            let value = point.flux * response * falloff;
            sum += value;
            record(point.source, value * normalization);
        });
        (sum * normalization, gloss * normalization)
    }
}

// A median split stores the tree directly in the photon array. Recompute
// the longest axis at each node so coplanar receivers need no empty slabs.
fn partition(points: &mut [Photon]) -> (Vec3, Vec3) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = -lo;
    for point in points.iter() {
        lo = lo.min(point.position);
        hi = hi.max(point.position);
    }
    if points.len() > 8 {
        let axis = (hi - lo).max_position();
        let (left, node, right) = points.select_nth_unstable_by(points.len() / 2, |a, b| {
            a.position[axis].total_cmp(&b.position[axis])
        });
        node.axis = axis;
        partition(left);
        partition(right);
    }
    (lo, hi)
}

fn visit(points: &[Photon], p: Vec3, radius: f32, f: &mut impl FnMut(&Photon)) {
    if points.len() <= 8 {
        for point in points {
            f(point);
        }
        return;
    }
    let mid = points.len() / 2;
    let point = &points[mid];
    let delta = p[point.axis] - point.position[point.axis];
    if delta < radius {
        visit(&points[..mid], p, radius, f);
    }
    if delta.abs() < radius {
        f(point);
    }
    if delta > -radius {
        visit(&points[mid + 1..], p, radius, f);
    }
}

#[cfg(test)]
mod tests;

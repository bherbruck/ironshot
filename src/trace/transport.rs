//! The analytic cards contribute radiance on secondary paths. They are
//! nonblocking photographic lights, independent of the camera backdrop.
//! Combine direct light and BSDF samples with the power heuristic.

use super::{
    PreparedScene,
    bvh::{Hit, Ray},
    dielectric::{self, Media},
    sampling::{self, Sample},
    subsurface,
};
use crate::Material;
use glam::Vec3;

fn mis(pdf: f32, other: f32) -> f32 {
    if pdf <= 0.0 {
        return 0.0;
    }
    1.0 / (1.0 + (other / pdf).powi(2))
}

struct Surface {
    material: Material,
    normal: Vec3,
    geometric: Vec3,
    origin: Vec3,
    view: Vec3,
    // The relative index is present only for the dielectric lobe.
    eta: Option<f32>,
    diffuse_exit: bool,
}

impl Surface {
    fn response(&self, dir: Vec3) -> (Vec3, f32) {
        let m = &self.material;
        let n = self.normal;
        if self.diffuse_exit {
            let pdf = n.dot(dir).max(0.0) * std::f32::consts::FRAC_1_PI;
            return (Vec3::splat(pdf), pdf);
        }
        if let Some(eta) = self.eta {
            dielectric::reflection(m, n, self.view, dir, eta)
        } else {
            (
                m.brdf(n, self.view, dir) * n.dot(dir),
                sampling::density(m, n, self.view, dir),
            )
        }
    }

    fn scatter(&self, sample: Sample, dim: usize) -> Option<(Vec3, Vec3, f32)> {
        if self.diffuse_exit {
            let dir = subsurface::cosine(self.normal, sample.disk(dim));
            let pdf = dir.dot(self.normal) * std::f32::consts::FRAC_1_PI;
            return (pdf > 0.0).then_some((dir, Vec3::ONE, pdf));
        }
        sampling::scatter(&self.material, self.normal, self.view, sample, dim)
    }
}

impl PreparedScene<'_> {
    /// Choose between the retained local lobes and transport from another
    /// surface point. One branch owns both direct and indirect estimates.
    fn subsurface_vertex(
        &self,
        surface: &mut Surface,
        instance: usize,
        start: Vec3,
        sample: Sample,
        dim: usize,
    ) -> Option<Vec3> {
        let mat = surface.material;
        let share = subsurface::share(&mat, surface.normal.dot(surface.view));
        // Give local gloss at least one sample in five on average.
        let probability = share * 0.8;
        if sample.draw(dim) >= probability {
            // The BRDF's transmission factor removes only diffuse energy.
            // Refraction was already ruled out for this opaque surface.
            surface.material.transmission = mat.subsurface;
            surface.material.subsurface = 0.0;
            return Some(Vec3::splat(1.0 / (1.0 - probability)));
        }
        let exit = self.walk(
            instance,
            start,
            surface.geometric,
            &mat,
            sample.interior(dim),
        )?;
        surface.origin = exit.origin;
        surface.geometric = exit.geometric;
        surface.normal = exit.normal;
        surface.view = exit.normal;
        surface.diffuse_exit = true;
        // Pigment is accounted for along the walk, so the exit is white.
        surface.material = Material {
            base_ior: 1.0,
            roughness: 1.0,
            albedo: Vec3::ONE,
            ..Default::default()
        };
        Some(exit.gain * (share / probability))
    }

    fn direct(
        &self,
        surface: &Surface,
        sample: Sample,
        dimension: usize,
        terminal: bool,
        media: &Media,
    ) -> Vec3 {
        let lights = &self.scene.lighting;
        let incident = |dir: Vec3, max: f32, radiance: Vec3, proposal: Option<f32>| {
            if surface.normal.dot(dir) <= 0.0
                || surface.geometric.dot(dir) <= 0.0
                || self
                    .bvh
                    .intersect(&Ray::new(surface.origin, dir), 0.0, max, true)
                    .is_some()
            {
                return Vec3::ZERO;
            }
            // Directional sources have no competing BSDF sample.
            if proposal.is_none() && surface.eta.is_none() && !surface.diffuse_exit {
                let n = surface.normal;
                return surface.material.brdf(n, surface.view, dir) * radiance * n.dot(dir);
            }
            let (transfer, bsdf_pdf) = surface.response(dir);
            let factor = match proposal {
                None => 1.0,
                Some(pdf) if pdf > 0.0 && pdf.is_finite() => {
                    if terminal {
                        1.0 / pdf
                    } else {
                        mis(pdf, bsdf_pdf) / pdf
                    }
                }
                Some(_) => return Vec3::ZERO,
            };
            transfer * radiance * factor
        };
        let mut sum = Vec3::ZERO;
        for light in &lights.lights {
            sum += incident(light.direction, f32::INFINITY, light.radiance, None);
        }
        let cards = lights.areas.len();
        if cards != 0 {
            let index = (sample.draw(dimension + 3) * cards as f32) as usize;
            if let Some((dir, distance, radiance, pdf)) = lights.areas[index.min(cards - 1)]
                .sample(surface.origin, sample.pair(dimension + 1))
            {
                sum += incident(
                    dir,
                    distance,
                    radiance * media.unscattered(distance),
                    Some(pdf / cards as f32),
                );
            }
        }
        if let Some(hdri) = &lights.hdri {
            let (dir, radiance, pdf) = hdri.sample(sample.pair(dimension + 8));
            sum += incident(dir, f32::INFINITY, radiance, Some(pdf));
        }
        if !self.emitters.is_empty()
            && let Some(light) = self.emitters.sample(
                self.scene,
                surface.origin,
                sample.draw(dimension + 11),
                sample.pair(dimension + 12),
            )
            && surface.normal.dot(light.direction) > 0.0
            && surface.geometric.dot(light.direction) > 0.0
        {
            // Test the actual first primitive. A fixed shadow-ray shortening
            // bias can either hit the emitter itself or skip a close blocker.
            let ray = Ray::new(surface.origin, light.direction);
            if self
                .bvh
                .intersect(&ray, 0.0, f32::INFINITY, false)
                .is_some_and(|h| (h.instance, h.face) == light.key)
            {
                let (transfer, pdf) = surface.response(light.direction);
                let w = if terminal { 1.0 } else { mis(light.pdf, pdf) };
                sum +=
                    transfer * light.radiance * media.unscattered(light.distance) * (w / light.pdf);
            }
        }
        sum
    }

    pub(super) fn path(&self, mut ray: Ray, mut next: Option<Hit>, sample: Sample) -> Vec3 {
        let lights = &self.scene.lighting;
        let mut weight = Vec3::ONE;
        let mut sum = Vec3::ZERO;
        let mut media = Media::default();
        // A back-facing first boundary can also occur with the camera
        // inside a glass shell. Initialize the segment before free flight.
        if let Some(hit) = &next
            && !hit.front_face
        {
            let mat = &self.scene.instances[hit.instance].material;
            if mat.transmission == 1.0 && mat.metallic == 0.0 {
                media.enter(mat);
            }
        }
        let mut eta_compensation = 1.0;
        // Delta events have no competing explicit light sample.
        let mut continuation: Option<f32> = None;
        // Count interfaces since the last opaque receiver. Exclude the
        // corresponding light-card paths only when the forward pass owns
        // that exact family of paths. Glass viewed directly stays visible.
        let mut chain: Option<u8> = None;
        for depth in 0..=self.settings.bounces {
            let stride = if self.emitters.is_empty() { 11 } else { 14 };
            let dim = 4 + stride * depth as usize;
            let flight = media.free_flight(sample, dim + 10);
            let boundary = next.as_ref().map_or(f32::INFINITY, |h| h.distance);
            if depth != 0 && !(chain.is_some_and(|n| n >= 2) && !media.inside()) {
                let limit = boundary.min(flight);
                for light in &lights.areas {
                    if let Some((distance, pdf)) = light.intersect(ray.origin, ray.direction)
                        && distance < limit
                    {
                        let w =
                            continuation.map_or(1.0, |p| mis(p, pdf / lights.areas.len() as f32));
                        sum += weight * media.attenuation(distance) * light.radiance * w;
                    }
                }
            }
            if flight < boundary {
                chain = None;
                weight *= media.attenuation(flight);
                let position = ray.origin + flight * ray.direction;
                let direction = media.scatter(ray.direction, sample.pair(dim + 4));
                ray = Ray::new(position, direction);
                continuation = None;
                if depth == self.settings.bounces || weight.max_element() <= 0.0 {
                    break;
                }
                next = self.bvh.intersect(&ray, 0.0, f32::INFINITY, false);
                continue;
            }
            let Some(hit) = next else {
                if depth == 0 {
                    return lights.background;
                }
                let mut sky = lights.dome(ray.direction);
                if let Some(hdri) = &lights.hdri {
                    let (radiance, pdf) = hdri.radiance_pdf(ray.direction);
                    let w = continuation.map_or(1.0, |p| mis(p, pdf));
                    sky += radiance * w;
                }
                return sum + weight * sky;
            };
            let instance = &self.scene.instances[hit.instance];
            let view = -ray.direction;
            let smooth = self.bvh.smooth_normal(self.scene, &hit, view);
            let (mut material, mapped) = instance.surface(hit.face, hit.weights, smooth);
            let normal = if mapped.dot(view) > 0.0 && mapped.dot(hit.normal) > 0.0 {
                mapped
            } else {
                hit.normal
            };
            let p = ray.origin + hit.distance * ray.direction;
            let epsilon = (p.abs().max_element() + hit.distance).max(1e-3) * 8.0 * f32::EPSILON;
            let offset = hit.normal * epsilon;
            let origin = p + offset;
            // Select a material component before sampling its lights so
            // both estimators use the same conditional directional density.
            let glass_fraction = material.transmission * (1.0 - material.metallic);
            let glass = glass_fraction > 0.0 && sample.draw(dim) < glass_fraction;
            weight *= if !media.inside() && !hit.front_face && glass {
                material.transmittance(hit.distance)
            } else {
                media.attenuation(hit.distance)
            };
            if material.emission.max_element() > 0.0 {
                // Only the emitted term has a competing mesh-light sample.
                // Reflected illumination on this surface keeps full weight.
                let w = continuation
                    .map_or(1.0, |pdf| mis(pdf, self.emitters.pdf(&hit, ray.direction)));
                sum += weight * material.emission * w;
            }
            if !glass && glass_fraction > 0.0 {
                material.metallic = (material.metallic / (1.0 - glass_fraction)).min(1.0);
                material.transmission = 0.0;
            }
            let eta = glass.then(|| media.eta(&material, hit.front_face));
            let mut surface = Surface {
                material,
                normal,
                geometric: hit.normal,
                origin,
                view,
                eta,
                diffuse_exit: false,
            };
            if material.subsurface > 0.0
                && material.scattering > 0.0
                && glass_fraction == 0.0
                && material.metallic < 1.0
                && hit.front_face
            {
                let Some(gain) =
                    self.subsurface_vertex(&mut surface, hit.instance, p - offset, sample, dim)
                else {
                    break;
                };
                weight *= gain;
            }
            let terminal = depth == self.settings.bounces;
            if let Some(map) = &self.caustics {
                if glass_fraction == 0.0 && material.metallic < 1.0 && !media.inside() {
                    let point = if surface.diffuse_exit {
                        surface.origin
                    } else {
                        p
                    };
                    sum += weight
                        * map.radiance(
                            hit.instance,
                            point,
                            surface.geometric,
                            surface.normal,
                            surface.view,
                            &surface.material,
                        );
                    chain = Some(0);
                } else if !glass {
                    chain = None;
                }
            }
            if !glass || (material.roughness > 0.0 && eta != Some(1.0)) {
                sum += weight * self.direct(&surface, sample, dim, terminal, &media);
            }
            if terminal {
                if !glass {
                    let mut local = surface.material;
                    if local.transmission > 0.0 {
                        local.albedo *= 1.0 - local.transmission;
                        local.transmission = 0.0;
                    }
                    sum += weight * lights.terminal(&local, surface.normal, surface.view);
                }
                break;
            }
            if glass {
                let inside = media.inside();
                let Some(event) =
                    media.cross(&material, normal, view, hit.front_face, sample, dim + 4)
                else {
                    break;
                };
                let dir = event.direction;
                if let Some(map) = &self.caustics {
                    chain = if inside || event.transmitted {
                        chain
                            .and_then(|n| n.checked_add(1))
                            .filter(|&n| n <= map.max_interfaces)
                    } else {
                        None
                    };
                }
                let side = dir.dot(hit.normal);
                if (event.transmitted && side >= 0.0) || (!event.transmitted && side <= 0.0) {
                    break;
                }
                weight *= event.factor;
                if event.transmitted {
                    eta_compensation /= event.eta * event.eta;
                    ray = Ray::new(p - offset, dir);
                    continuation = None;
                } else {
                    continuation = if material.roughness == 0.0 {
                        None
                    } else {
                        Some(surface.response(dir).1)
                    };
                    ray = Ray::new(origin, dir);
                }
            } else {
                let Some((dir, factor, pdf)) = surface.scatter(sample, dim + 4) else {
                    break;
                };
                if dir.dot(surface.geometric) <= 0.0 {
                    break;
                }
                weight *= factor;
                continuation = Some(pdf);
                ray = Ray::new(surface.origin, dir);
            }
            if !weight.is_finite() || weight.max_element() <= 0.0 {
                break;
            }
            if depth >= 2 {
                // Undo refractive radiance scaling for the survival estimate.
                let survival = (weight.max_element() * eta_compensation).clamp(0.05, 0.95);
                if sample.draw(dim + 7) >= survival {
                    break;
                }
                weight /= survival;
            }
            next = self.bvh.intersect(&ray, 0.0, f32::INFINITY, false);
        }
        sum
    }
}

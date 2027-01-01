//! The analytic cards contribute radiance on secondary paths. They are
//! nonblocking photographic lights, independent of the camera backdrop.
//! Combine explicit light samples with BSDF and phase-function samples
//! using the power heuristic.

use super::{
    CameraSegment, OpenPbrBsdf, Phase, PreparedScene,
    bvh::Ray,
    dielectric::{self, Media},
    dispersion::Band,
    fiber::Event,
    guiding::{self, Observation, Proposal},
    passes::{LightPass, LightSource, Recorder},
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

struct Surface<'a> {
    material: Material,
    normal: Vec3,
    geometric: Vec3,
    origin: Vec3,
    view: Vec3,
    // The relative index is present only for the dielectric lobe.
    eta: Option<f32>,
    diffuse_exit: bool,
    guide: Option<Proposal<'a>>,
    fiber: Option<&'a Event>,
    layered: Option<&'a OpenPbrBsdf>,
}

/// Explicit samples of finite lights are available at both surfaces
/// and volume collisions. The latter have no surface cosine or horizon.
enum Vertex<'a> {
    Surface(&'a Surface<'a>),
    Volume {
        position: Vec3,
        forward: Vec3,
        phase: Phase,
    },
}

struct DirectOutput<'a, 'b> {
    glossy: Option<&'a mut Vec3>,
    passes: Option<&'a mut Recorder<'b>>,
    weight: Vec3,
}

impl Vertex<'_> {
    fn accepts(&self, dir: Vec3) -> bool {
        match self {
            Self::Surface(s) => {
                s.fiber.is_some() || (s.normal.dot(dir) > 0.0 && s.geometric.dot(dir) > 0.0)
            }
            Self::Volume { .. } => true,
        }
    }

    fn response(&self, dir: Vec3) -> (Vec3, f32) {
        match self {
            Self::Surface(s) => s.response(dir),
            Self::Volume { forward, phase, .. } => {
                let pdf = phase.pdf(forward.dot(dir));
                (Vec3::splat(pdf), pdf)
            }
        }
    }

    fn spawn(&self, scene: &PreparedScene<'_>, dir: Vec3) -> Ray {
        match self {
            Self::Surface(s) => s.spawn(scene, dir),
            Self::Volume { position, .. } => Ray::new(*position, dir),
        }
    }
}

impl Surface<'_> {
    fn spawn(&self, scene: &PreparedScene<'_>, dir: Vec3) -> Ray {
        match self.fiber {
            Some(fiber) => fiber.spawn(scene, self.origin, dir),
            None => Ray::new(self.origin, dir),
        }
    }

    // The reflection evaluator multiplies only the diffuse lobe by
    // (1 - transmission). Suppress it to isolate GGX and clearcoat,
    // including metallic tint, anisotropy and Fresnel attenuation.
    fn glossy_share(&self, dir: Vec3) -> Vec3 {
        if let Some(layers) = self.layered {
            let r = layers.evaluate(dir);
            return r.glossy / r.value().max(Vec3::splat(f32::MIN_POSITIVE));
        }
        if self.fiber.is_some() {
            return Vec3::splat(f32::from(dir.dot(self.geometric) >= 0.));
        }
        if self.diffuse_exit {
            return Vec3::ZERO;
        }
        if self.eta.is_some() || self.material.metallic == 1.0 {
            return Vec3::ONE;
        }
        let specular = Material {
            transmission: 1.0,
            ..self.material
        };
        let full = self.material.brdf(self.normal, self.view, dir);
        let gloss = specular.brdf(self.normal, self.view, dir);
        (gloss / full.max(Vec3::splat(f32::MIN_POSITIVE))).clamp(Vec3::ZERO, Vec3::ONE)
    }

    fn response(&self, dir: Vec3) -> (Vec3, f32) {
        if let Some(fiber) = self.fiber {
            let response = fiber.kernel.evaluate(dir);
            return (response.value, response.pdf);
        }
        let m = &self.material;
        let n = self.normal;
        if let Some(layers) = self.layered {
            let r = layers.evaluate(dir);
            let pdf = self.guide.map_or(r.pdf, |g| g.mixture_pdf(dir, r.pdf));
            return (r.value(), pdf);
        }
        if self.diffuse_exit {
            let pdf = n.dot(dir).max(0.0) * std::f32::consts::FRAC_1_PI;
            return (Vec3::splat(pdf), pdf);
        }
        if let Some(eta) = self.eta {
            dielectric::reflection(m, n, self.view, dir, eta)
        } else {
            let pdf = sampling::density(m, n, self.view, dir);
            (
                m.brdf(n, self.view, dir) * n.dot(dir),
                self.guide.map_or(pdf, |g| g.mixture_pdf(dir, pdf)),
            )
        }
    }

    fn scatter(&self, sample: Sample, base: usize) -> Option<(Vec3, Vec3, f32)> {
        let dim = base + 4;
        if let Some(fiber) = self.fiber {
            // The opaque fibre leaves the glass selection dimension free.
            let u = glam::Vec4::new(
                sample.draw(base),
                sample.draw(dim),
                sample.draw(dim + 1),
                sample.draw(dim + 2),
            );
            let event = fiber.kernel.sample(u)?;
            return Some((event.direction, event.weight, event.pdf));
        }
        if self.diffuse_exit {
            let dir = subsurface::cosine(self.normal, sample.disk(dim));
            let pdf = dir.dot(self.normal) * std::f32::consts::FRAC_1_PI;
            return (pdf > 0.0).then_some((dir, Vec3::ONE, pdf));
        }
        if let Some(guide) = self.guide
            && sample.draw(base) < guide.strength
        {
            let dir = guide.direction(sample.draw(dim + 2), sample.pair(dim));
            let (transfer, pdf) = self.response(dir);
            return (pdf > 0.0 && pdf.is_finite()).then(|| (dir, transfer / pdf, pdf));
        }
        let (dir, weight, pdf) = if let Some(layers) = self.layered {
            let u = Vec3::new(sample.draw(dim + 2), sample.draw(dim), sample.draw(dim + 1));
            let event = layers.sample(u)?;
            (event.direction, event.weight, event.pdf)
        } else {
            sampling::scatter(&self.material, self.normal, self.view, sample, dim)?
        };
        if let Some(guide) = self.guide {
            let mixture = guide.mixture_pdf(dir, pdf);
            return Some((dir, weight * (pdf / mixture), mixture));
        }
        Some((dir, weight, pdf))
    }
}

impl PreparedScene<'_> {
    /// Choose between the retained local lobes and transport from another
    /// surface point. One branch owns both direct and indirect estimates.
    fn subsurface_vertex(
        &self,
        surface: &mut Surface<'_>,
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
        vertex: Vertex<'_>,
        sample: Sample,
        dimension: usize,
        terminal: bool,
        media: &Media,
        mut output: DirectOutput<'_, '_>,
    ) -> Vec3 {
        let lights = &self.scene.lighting;
        let origin = match &vertex {
            Vertex::Surface(s) => s.origin,
            Vertex::Volume { position, .. } => *position,
        };
        let mut record = |source, dir: Vec3, value: Vec3| {
            if let Some(out) = output.passes.as_deref_mut() {
                out.source(source, output.weight * value);
            }
            if let Some(target) = output.glossy.as_deref_mut()
                && let Vertex::Surface(surface) = &vertex
            {
                *target += value * surface.glossy_share(dir);
            }
            value
        };
        let mut incident = |source, dir: Vec3, max: f32, radiance: Vec3, proposal: Option<f32>| {
            if !vertex.accepts(dir) {
                return Vec3::ZERO;
            }
            let shadow = vertex.spawn(self, dir);
            let remaining = max - (shadow.origin - origin).dot(dir);
            let visibility = self.bvh.visibility(self.scene, &shadow, remaining, None);
            if visibility == 0.0 {
                return Vec3::ZERO;
            }
            let radiance =
                radiance * visibility * self.grid_transmission(&shadow, 0., remaining, true);
            // Delta sources have no competing BSDF sample.
            if proposal.is_none()
                && let Vertex::Surface(surface) = &vertex
                && surface.eta.is_none()
                && surface.fiber.is_none()
                && surface.layered.is_none()
                && !surface.diffuse_exit
            {
                let n = surface.normal;
                return record(
                    source,
                    dir,
                    surface.material.brdf(n, surface.view, dir) * radiance * n.dot(dir),
                );
            }
            let (transfer, path_pdf) = vertex.response(dir);
            let factor = match proposal {
                None => 1.0,
                Some(pdf) if pdf > 0.0 && pdf.is_finite() => {
                    if terminal {
                        1.0 / pdf
                    } else {
                        mis(pdf, path_pdf) / pdf
                    }
                }
                Some(_) => return Vec3::ZERO,
            };
            record(source, dir, transfer * radiance * factor)
        };
        let mut sum = Vec3::ZERO;
        // Open grids can see the sky. Inside a glass shell a continuation
        // must first cross the refracting boundary.
        let open = matches!(vertex, Vertex::Surface(_)) || !media.inside();
        if open {
            for (index, light) in lights.lights.iter().enumerate() {
                sum += incident(
                    LightSource::Directional(index),
                    light.direction,
                    f32::INFINITY,
                    light.radiance,
                    None,
                );
            }
        }
        for (index, light) in lights.punctual.iter().enumerate() {
            if let Some((beam, distance)) = light.sample(origin) {
                sum += incident(
                    LightSource::Punctual(index),
                    beam.direction,
                    distance,
                    beam.radiance * media.unscattered(distance),
                    None,
                );
            }
        }
        let cards = lights.areas.len();
        if cards != 0 {
            let index = ((sample.draw(dimension + 3) * cards as f32) as usize).min(cards - 1);
            if let Some((dir, distance, radiance, pdf)) =
                lights.areas[index].sample_towards(origin, sample.pair(dimension + 1))
                && radiance.max_element() > 0.0
            {
                sum += incident(
                    LightSource::Area(index),
                    dir,
                    distance,
                    radiance * media.unscattered(distance),
                    Some(pdf / cards as f32),
                );
            }
        }
        if open && let Some(hdri) = &lights.hdri {
            let (dir, radiance, pdf) = hdri.sample(sample.pair(dimension + 8));
            sum += incident(
                LightSource::Environment,
                dir,
                f32::INFINITY,
                radiance,
                Some(pdf),
            );
        }
        if !self.emitters.is_empty()
            && let Some(light) = self.emitters.sample(
                self.scene,
                origin,
                sample.draw(dimension + 11),
                sample.pair(dimension + 12),
            )
            && vertex.accepts(light.direction)
        {
            // Test the actual first primitive. A fixed shadow-ray shortening
            // bias can either hit the emitter itself or skip a close blocker.
            let ray = vertex.spawn(self, light.direction);
            let visibility = self
                .bvh
                .visibility(self.scene, &ray, f32::INFINITY, Some(light.key));
            if visibility > 0.0 {
                let (transfer, pdf) = vertex.response(light.direction);
                let w = if terminal { 1.0 } else { mis(light.pdf, pdf) };
                sum += record(
                    LightSource::Mesh(self.scene.instances[light.key.0].id),
                    light.direction,
                    transfer
                        * light.radiance
                        * media.unscattered(light.distance)
                        * self.grid_transmission(&ray, 0., light.distance, true)
                        * (w / light.pdf)
                        * visibility,
                );
            }
        }
        sum
    }

    pub(super) fn trace_band(
        &self,
        camera: CameraSegment,
        sample: Sample,
        band: &mut Band,
        mut training: Option<&mut Vec<Observation>>,
        mut passes: Option<&mut Recorder<'_>>,
    ) -> Vec3 {
        let CameraSegment {
            mut ray,
            mut next,
            near,
            far,
            flight: camera_flight,
        } = camera;
        let lights = &self.scene.lighting;
        let mut weight = Vec3::ONE;
        let mut sum = Vec3::ZERO;
        let mut media = Media::default();
        // A back-facing first boundary can also occur with the camera
        // inside a glass shell. Initialize the segment before free flight.
        if let Some(hit) = &next
            && !hit.front_face
            && self.scene.instances[hit.instance].material.transmission == 1.0
        {
            let (mut mat, _) =
                self.scene.instances[hit.instance].surface(hit.face, hit.weights, hit.normal);
            if mat.transmission == 1.0 && mat.metallic == 0.0 {
                band.tune(&mut mat, sample);
                media.enter(&mat);
            }
        }
        let mut eta_compensation = 1.0;
        // Delta events have no competing explicit light sample.
        let mut continuation: Option<f32> = None;
        let mut fiber_travel = 0.0;
        // Count interfaces since the last opaque receiver. Exclude the
        // corresponding finite-light paths only when the forward pass owns
        // that exact family of paths. Glass viewed directly stays visible.
        let mut chain: Option<u8> = None;
        for depth in 0..=self.settings.bounces {
            // A transmitted fibre ray already crossed the tube before
            // traversal. Match the light sampler's squared distance from
            // the scattering point, including that chord on this leg only.
            let chord = std::mem::take(&mut fiber_travel);
            let finite_pdf = |distance: f32, pdf: f32| {
                if chord > 0.0 && distance > 0.0 {
                    pdf * (1.0 + chord / distance).powi(2)
                } else {
                    pdf
                }
            };
            let stride = if self.emitters.is_empty() { 11 } else { 14 };
            let dim = sampling::FIRST_BOUNCE + stride * depth as usize;
            let solid_flight = media.free_flight(sample, dim + 10);
            let min = if depth == 0 { near } else { 0. };
            let max = if depth == 0 { far } else { f32::INFINITY };
            let boundary = next.as_ref().map_or(max, |h| h.distance);
            let grid = if depth == 0
                && let Some(branch) = camera_flight
            {
                branch
            } else {
                self.grid_flight(&ray, min, boundary.min(solid_flight), &media, sample, dim)
            };
            let flight = grid
                .collision
                .map_or(solid_flight, |(distance, _)| distance);
            if grid.emission.max_element() > 0. {
                let value = weight * grid.emission;
                sum += value;
                if let Some(out) = passes.as_deref_mut() {
                    // Grids have no mesh ID. Assign their self-emission
                    // to the environment group, keeping beauty additive.
                    out.source(LightSource::Environment, value);
                    if depth == 0 {
                        out.primary(LightPass::Emission, value);
                    } else {
                        out.deposit(value, depth == 1);
                    }
                }
            }
            let photon_path = chain.is_some_and(|n| n >= 2) && !media.inside();
            if depth != 0 && !photon_path {
                let limit = boundary.min(flight);
                // A focused beam's proposal depends on distance to the card
                // plane. Evaluate it at the original fibre scattering point.
                let origin = ray.origin - ray.direction * chord;
                for (index, light) in lights.areas.iter().enumerate() {
                    if let Some((travel, pdf)) = light.intersect_towards(origin, ray.direction)
                        && travel > chord
                        && travel - chord < limit
                    {
                        let distance = travel - chord;
                        let emission = light.emission(-ray.direction);
                        if emission.max_element() <= 0.0 {
                            continue;
                        }
                        let w =
                            continuation.map_or(1.0, |p| mis(p, pdf / lights.areas.len() as f32));
                        let value = weight
                            * media.attenuation(distance)
                            * self.grid_transmission(&ray, 0., distance, false)
                            * emission
                            * w;
                        sum += value;
                        if let Some(out) = passes.as_deref_mut() {
                            out.source(LightSource::Area(index), value);
                            out.deposit(value, depth == 1);
                        }
                    }
                }
            }
            weight *= grid.transmission;
            if grid.collision.is_some() || flight < boundary {
                chain = None;
                weight *= media.attenuation(flight);
                let position = ray.origin + flight * ray.direction;
                let forward = ray.direction;
                let terminal = depth == self.settings.bounces;
                let finite_lights = !lights.areas.is_empty() || !self.emitters.is_empty();
                let open = !media.inside();
                let phase = grid
                    .collision
                    .map_or_else(|| media.phase(), |(_, phase)| phase);
                if finite_lights
                    || !lights.punctual.is_empty()
                    || (open && (!lights.lights.is_empty() || lights.hdri.is_some()))
                {
                    let vertex = Vertex::Volume {
                        position,
                        forward,
                        phase,
                    };
                    let output = DirectOutput {
                        glossy: None,
                        passes: passes.as_deref_mut(),
                        weight,
                    };
                    let value = weight * self.direct(vertex, sample, dim, terminal, &media, output);
                    sum += value;
                    if let Some(out) = passes.as_deref_mut() {
                        out.deposit(value, depth == 0);
                    }
                }
                if weight.max_element() <= 0.0 {
                    break;
                }
                let direction = phase.sample(forward, sample.pair(dim + 4));
                ray = Ray::new(position, direction);
                if terminal {
                    // HDRIs and finite lights were sampled explicitly.
                    // The phase-sampled dome remains a direct source.
                    if open && (lights.studio.is_some() || lights.ambient.max_element() > 0.) {
                        let visibility = self.bvh.visibility(self.scene, &ray, f32::INFINITY, None);
                        let value = weight
                            * lights.dome(direction)
                            * visibility
                            * self.grid_transmission(&ray, 0., f32::INFINITY, true);
                        sum += value;
                        if let Some(out) = passes.as_deref_mut() {
                            out.source(LightSource::Environment, value);
                            out.deposit(value, depth == 0);
                        }
                    }
                    break;
                }
                continuation = (finite_lights || (open && lights.hdri.is_some()))
                    .then(|| phase.pdf(forward.dot(direction)));
                next = self.bvh.continuation(self.scene, &ray, sample, depth + 1);
                continue;
            }
            let Some(hit) = next else {
                if depth == 0 {
                    if self.transparent {
                        return sum;
                    }
                    let value = weight * lights.background;
                    if let Some(out) = passes.as_deref_mut() {
                        out.primary(LightPass::Environment, value);
                        out.source(LightSource::Background, value);
                    }
                    return sum + value;
                }
                let mut sky = lights.dome(ray.direction);
                if let Some(hdri) = &lights.hdri {
                    let (radiance, pdf) = hdri.radiance_pdf(ray.direction);
                    let w = continuation.map_or(1.0, |p| mis(p, pdf));
                    sky += radiance * w;
                }
                let value = weight * sky;
                if let Some(out) = passes.as_deref_mut() {
                    out.source(LightSource::Environment, value);
                    out.deposit(value, depth == 1);
                }
                return sum + value;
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
            if glass {
                band.tune(&mut material, sample);
            }
            weight *= if !media.inside() && !hit.front_face && glass {
                material.transmittance(hit.distance)
            } else {
                media.attenuation(hit.distance)
            };
            if !photon_path && material.emission.max_element() > 0.0 {
                // Only the emitted term has a competing mesh-light sample.
                // Reflected illumination on this surface keeps full weight.
                let w = continuation.map_or(1.0, |pdf| {
                    let light_pdf = self.emitters.pdf(&hit, ray.direction);
                    mis(pdf, finite_pdf(hit.distance, light_pdf))
                });
                let value = weight * material.emission * w;
                sum += value;
                if let Some(out) = passes.as_deref_mut() {
                    out.source(LightSource::Mesh(instance.id), value);
                    if depth == 0 {
                        out.primary(LightPass::Emission, value);
                    } else {
                        out.deposit(value, depth == 1);
                    }
                }
            }
            if !glass && glass_fraction > 0.0 {
                material.metallic = (material.metallic / (1.0 - glass_fraction)).min(1.0);
                material.transmission = 0.0;
            }
            let eta = glass.then(|| media.eta(&material, hit.front_face));
            let terminal = depth == self.settings.bounces;
            let fiber = self.fiber_event(&hit, view, offset);
            let layered = if fiber.is_none() && !self.openpbr.is_empty() {
                self.layered_bsdf(hit.instance, &material, normal, view)
            } else {
                None
            };
            // The component-selection variate is free only on an opaque
            // surface with no subsurface walk. Glass keeps its own PDF.
            let eligible = (self.guide.is_some() || training.is_some())
                && !terminal
                && glass_fraction == 0.0
                && fiber.is_none()
                && guiding::eligible(&material);
            let mut surface = Surface {
                material,
                normal,
                geometric: hit.normal,
                origin: if fiber.is_some() { p } else { origin },
                view,
                eta,
                diffuse_exit: false,
                fiber: fiber.as_ref(),
                layered: layered.as_ref(),
                guide: self
                    .guide
                    .as_ref()
                    .filter(|_| eligible)
                    .and_then(|g| g.proposal(origin, normal)),
            };
            if fiber.is_none()
                && material.subsurface > 0.0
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
            if let Some(map) = &self.caustics {
                if fiber.is_none()
                    && glass_fraction == 0.0
                    && material.metallic < 1.0
                    && !media.inside()
                {
                    let point = if surface.diffuse_exit {
                        surface.origin
                    } else {
                        p
                    };
                    let receiver = super::caustics::Receiver {
                        instance: hit.instance,
                        position: point,
                        geometric: surface.geometric,
                        normal: surface.normal,
                        view: surface.view,
                        layered: surface.layered,
                    };
                    let split = depth == 0 && passes.is_some() && !surface.diffuse_exit;
                    let (total, glossy) =
                        map.radiance(&receiver, &surface.material, split, |source, value| {
                            if let Some(out) = passes.as_deref_mut() {
                                out.source(source, weight * value);
                            }
                        });
                    let value = weight * total;
                    sum += value;
                    if let Some(out) = passes.as_deref_mut() {
                        // Focused photons have already crossed at least
                        // two interfaces before reaching this surface.
                        if depth == 0 {
                            out.split(value, weight * glossy, false);
                        } else {
                            out.deposit(value, false);
                        }
                    }
                    chain = Some(0);
                } else if !glass {
                    chain = None;
                }
            }
            if !glass || (material.roughness > 0.0 && eta != Some(1.0)) {
                let mut glossy = Vec3::ZERO;
                let split = (depth == 0 && passes.is_some()).then_some(&mut glossy);
                let value = weight
                    * self.direct(
                        Vertex::Surface(&surface),
                        sample,
                        dim,
                        terminal,
                        &media,
                        DirectOutput {
                            glossy: split,
                            passes: passes.as_deref_mut(),
                            weight,
                        },
                    );
                sum += value;
                if let Some(out) = passes.as_deref_mut() {
                    if depth == 0 {
                        if fiber.is_some() {
                            let reflected = (weight * glossy).min(value);
                            out.primary(LightPass::GlossyDirect, reflected);
                            out.primary(LightPass::TransmissionDirect, value - reflected);
                        } else {
                            out.split(value, weight * glossy, true);
                        }
                    } else {
                        out.deposit(value, false);
                    }
                }
            }
            if terminal {
                if fiber.is_some() || layered.is_some() {
                    // The HDRI was sampled above. The last BSDF event
                    // can see the analytic dome only through a clear path.
                    if (lights.studio.is_some() || lights.ambient.max_element() > 0.)
                        && let Some((dir, factor, _)) = surface.scatter(sample, dim)
                        && (fiber.is_some() || dir.dot(surface.geometric) > 0.)
                    {
                        let sky = surface.spawn(self, dir);
                        let visibility = self.bvh.visibility(self.scene, &sky, f32::INFINITY, None);
                        let value = weight
                            * factor
                            * lights.dome(dir)
                            * visibility
                            * self.grid_transmission(&sky, 0., f32::INFINITY, true);
                        sum += value;
                        if let Some(out) = passes.as_deref_mut() {
                            out.source(LightSource::Environment, value);
                            if depth == 0 && layered.is_some() {
                                out.split(value, value * surface.glossy_share(dir), true);
                            } else if depth == 0 {
                                let pass = if dir.dot(surface.geometric) < 0. {
                                    LightPass::TransmissionDirect
                                } else {
                                    LightPass::GlossyDirect
                                };
                                out.primary(pass, value);
                            } else {
                                out.deposit(value, false);
                            }
                        }
                    }
                } else if !glass {
                    let mut local = surface.material;
                    if local.transmission > 0.0 {
                        local.albedo *= 1.0 - local.transmission;
                        local.transmission = 0.0;
                    }
                    let value = weight * lights.terminal(&local, surface.normal, surface.view);
                    sum += value;
                    if let Some(out) = passes.as_deref_mut() {
                        out.source(LightSource::Environment, value);
                        if depth == 0 {
                            // Preserve F0 and eliminate diffuse studio response.
                            // Ambient is an albedo approximation for both lobes.
                            let metal = Material {
                                metallic: 1.0,
                                albedo: local.f0(),
                                ..local
                            };
                            let gloss = lights.terminal(&metal, surface.normal, surface.view)
                                - lights.ambient * metal.albedo
                                + lights.ambient * local.albedo * local.metallic;
                            let glossy = if surface.diffuse_exit {
                                Vec3::ZERO
                            } else {
                                weight * gloss
                            };
                            out.split(value, glossy, true);
                        } else {
                            out.deposit(value, false);
                        }
                    }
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
                if depth == 0
                    && let Some(out) = passes.as_deref_mut()
                {
                    if event.transmitted {
                        out.transmission();
                    } else {
                        out.reflection(Vec3::ONE);
                    }
                }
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
                let Some((dir, factor, pdf)) = surface.scatter(sample, dim) else {
                    break;
                };
                if fiber.is_none() && dir.dot(surface.geometric) <= 0.0 {
                    break;
                }
                if eligible && let Some(records) = training.as_deref_mut() {
                    records.push(Observation::new(origin, normal, dir, sum));
                }
                if depth == 0
                    && let Some(out) = passes.as_deref_mut()
                {
                    if fiber.is_some() && dir.dot(surface.geometric) < 0. {
                        out.transmission();
                    } else {
                        out.reflection(surface.glossy_share(dir));
                    }
                }
                weight *= factor;
                continuation = Some(pdf);
                ray = surface.spawn(self, dir);
                if fiber.is_some() {
                    fiber_travel = (ray.origin - p).dot(dir).max(0.0);
                }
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
            next = self.bvh.continuation(self.scene, &ray, sample, depth + 1);
        }
        sum
    }
}

//! Front-to-back coverage of geometric intersections. Null surfaces
//! leave the ray origin, clip interval and bounce count unchanged.
use super::{Bvh, Hit, Ray, Scene};
use crate::{shading::AlphaMode, trace::Sample};

pub(super) fn enabled(scene: &Scene) -> bool {
    scene.instances.iter().any(|part| {
        part.visible
            && !matches!(part.material.alpha_mode, AlphaMode::Opaque)
            && (part.material.coverage(1.0) < 1.0
                || (part.mesh.uvs().is_some()
                    && part
                        .textures
                        .as_ref()
                        .is_some_and(|t| t.base_color.is_some())))
    })
}

impl Bvh {
    /// Iterate positive-coverage layers in distance order. Different
    /// instances at the same depth retain the BVH's deterministic order.
    /// Two faces on the same shared edge represent a single layer.
    pub(in crate::trace) fn layers<'a>(
        &'a self,
        scene: &'a Scene,
        ray: &'a Ray,
        mut first: Option<Hit>,
        max: f32,
    ) -> impl Iterator<Item = (Hit, f32)> + 'a {
        let mut previous = None::<(f32, usize)>;
        std::iter::from_fn(move || {
            loop {
                let hit = if let Some((distance, index)) = previous {
                    self.intersect_if(ray, distance, max, false, |h| {
                        h.distance > distance || h.instance > index
                    })?
                } else {
                    first.take()?
                };
                let coverage = scene.instances[hit.instance].coverage(hit.face, hit.weights);
                previous = (coverage < 1.0).then_some((hit.distance, hit.instance));
                if coverage > 0.0 {
                    return Some((hit, coverage));
                }
            }
        })
    }

    /// Stable picking follows the nearest visible layer independently of
    /// the Monte Carlo sample chosen for shading.
    pub(in crate::trace) fn front(
        &self,
        scene: &Scene,
        ray: &Ray,
        min: f32,
        max: f32,
    ) -> Option<Hit> {
        let hit = self.intersect(ray, min, max, false);
        if !self.has_alpha {
            return hit;
        }
        self.layers(scene, ray, hit, max).next().map(|(h, _)| h)
    }

    /// Conditional on hitting the foreground, choose one surface with
    /// probability proportional to its front-to-back contribution. The
    /// backdrop and film alpha are integrated analytically for this ray.
    pub(in crate::trace) fn primary(
        &self,
        scene: &Scene,
        ray: &Ray,
        first: Option<Hit>,
        far: f32,
        sample: Sample,
    ) -> (Option<Hit>, f32) {
        if !self.has_alpha || first.is_none() {
            return (first, f32::from(first.is_some()));
        }
        let mut selected = None;
        let mut opacity = 0.0_f64;
        for (layer, (hit, a)) in self.layers(scene, ray, first, far).enumerate() {
            let mass = (1.0 - opacity) * f64::from(a);
            opacity += mass;
            if layer == 0 || f64::from(sample.opacity(0, layer)) * opacity < mass {
                selected = Some(hit);
            }
            if opacity >= 1.0 {
                break;
            }
        }
        (selected, opacity as f32)
    }

    /// One uniform variate chooses between all layers and a miss. Null
    /// events consume neither a material bounce nor a medium transition.
    pub(in crate::trace) fn continuation(
        &self,
        scene: &Scene,
        ray: &Ray,
        sample: Sample,
        depth: u32,
    ) -> Option<Hit> {
        let first = self.intersect(ray, 0.0, f32::INFINITY, false);
        if !self.has_alpha || first.is_none() {
            return first;
        }
        let mut remaining = 1.0_f64;
        let threshold = f64::from(sample.opacity(depth, 0));
        for (hit, a) in self.layers(scene, ray, first, f32::INFINITY) {
            remaining *= 1.0 - f64::from(a);
            if threshold >= remaining {
                return Some(hit);
            }
        }
        None
    }

    /// Direct connections integrate blockers exactly. A sampled mesh
    /// emitter already includes its own opacity in its emitted radiance.
    pub(in crate::trace) fn visibility(
        &self,
        scene: &Scene,
        ray: &Ray,
        max: f32,
        target: Option<(usize, usize)>,
    ) -> f32 {
        if !self.has_alpha {
            let hit = self.intersect(ray, 0.0, max, target.is_none());
            return f32::from(hit.map(|h| (h.instance, h.face)) == target);
        }
        let first = self.intersect(ray, 0.0, max, false);
        let mut transmission = 1.0;
        for (hit, a) in self.layers(scene, ray, first, max) {
            if target == Some((hit.instance, hit.face)) {
                return transmission;
            }
            transmission *= 1.0 - a;
            if transmission <= 0.0 {
                return 0.0;
            }
        }
        if target.is_none() { transmission } else { 0.0 }
    }
}

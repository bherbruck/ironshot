//! Visual whitewater. Sample velocity variation across wet neighbours
//! and shed small ballistic tracers only through exposed faces.

use super::{Grid, Liquid, Particle, Spray};
use glam::Vec3;

impl Grid {
    fn random(&mut self) -> f32 {
        self.random = self.random.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.random >> 8) as f32 / 16777216.
    }

    fn centered(&self, i: usize) -> Vec3 {
        let v = self.nodes[i].velocity;
        Vec3::from_array(std::array::from_fn(|k| {
            0.5 * (v[k] + self.nodes[i + self.stride[k]].velocity[k])
        }))
    }

    pub(super) fn shed(&mut self, p: Particle, pic: Vec3, liquid: &Liquid, dt: f32) {
        let spacing = liquid.spacing;
        if self.spray.len() >= self.options.max_spray as usize {
            return;
        }
        let i = self.cell(p.position);
        if self.nodes[i].row == 0 {
            return;
        }
        let v = self.centered(i);
        let mut energy = v.distance_squared(p.velocity);
        let mut samples = 1.;
        let mut open = Vec3::ZERO;
        let mut outward = Vec3::ZERO;
        let mut best = f32::NEG_INFINITY;
        for (k, &stride) in self.stride.iter().enumerate() {
            for (j, face, sign) in [(i - stride, i, -1.), (i + stride, i + stride, 1.)] {
                if self.nodes[face].blocked[k] {
                    continue;
                }
                if self.nodes[j].row != 0 {
                    energy += v.distance_squared(self.centered(j));
                    samples += 1.;
                } else {
                    let n = sign * Vec3::AXES[k];
                    open += n;
                    let speed = n.dot(pic);
                    if speed > best {
                        best = speed;
                        outward = n;
                    }
                }
            }
        }
        let fluctuation = (energy / samples).sqrt();
        if !best.is_finite() || fluctuation <= self.options.spray_threshold {
            return;
        }
        let intensity = 1. - self.options.spray_threshold / fluctuation;
        if self.random() >= self.options.spray_rate * intensity * dt {
            return;
        }
        let normal = open.normalize_or(outward);
        let jitter = Vec3::new(self.random(), self.random(), self.random()) - 0.5;
        let position = p.position + normal * spacing * 0.65;
        let velocity = pic + fluctuation * (normal * (0.7 + self.random()) + jitter);
        let radius = spacing * (0.05 + 0.13 * self.random());
        if !position.cmpge(liquid.min + radius).all()
            || !position.cmple(liquid.max - radius).all()
            || liquid
                .obstacles
                .iter()
                .any(|s| s.distance(position) < radius)
        {
            return;
        }
        let lifetime = 0.12 + 0.52 * self.random();
        self.spray.push(Spray {
            position,
            velocity,
            radius,
            lifetime,
            age: 0.,
        });
    }

    pub(super) fn advance_spray(&mut self, liquid: &Liquid, dt: f32) {
        let mut i = 0;
        while i < self.spray.len() {
            let mut s = self.spray[i];
            s.age += dt;
            s.velocity = (s.velocity + liquid.gravity * dt) * (-1.5 * dt).exp();
            s.position += dt * s.velocity;
            if s.age >= s.lifetime
                || !s.position.cmpge(liquid.min).all()
                || !s.position.cmple(liquid.max).all()
                || liquid
                    .obstacles
                    .iter()
                    .any(|solid| solid.distance(s.position) < s.radius)
                || (s.age > 0.025 && self.nodes[self.cell(s.position)].row != 0)
            {
                self.spray.swap_remove(i);
            } else {
                self.spray[i] = s;
                i += 1;
            }
        }
    }
}

use super::{Collider, HairError, Quat, Root, Settings, StrandPoint, Vec3};

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Particle {
    pub(super) rest: Vec3,
    pub(super) previous: Vec3,
    pub(super) velocity: Vec3,
    pub(super) length: f32,
    pub(super) repair: Vec3,
    ratio: f32,
    bend: Vec3,
    lambda: Vec3,
    contact: Vec3,
}

impl Particle {
    fn at(rest: Vec3) -> Self {
        Self {
            rest,
            previous: rest,
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Guide {
    pub(super) points: Vec<StrandPoint>,
    pub(super) root: Root,
    pub(super) particles: Vec<Particle>,
}

impl Guide {
    pub(super) fn new(path: &[StrandPoint]) -> Result<Self, HairError> {
        if path.len() < 2
            || path
                .iter()
                .any(|p| !p.position.is_finite() || !p.radius.is_finite() || p.radius <= 0.)
        {
            return Err(HairError::Guide);
        }
        let mut particles = Vec::with_capacity(path.len());
        particles.push(Particle::at(path[0].position));
        let mut previous = Vec3::ZERO;
        for (i, edge) in path.windows(2).enumerate() {
            let delta = edge[1].position - edge[0].position;
            let length = delta.length();
            if !length.is_normal() {
                return Err(HairError::Guide);
            }
            let ratio = if i == 0 {
                0.
            } else {
                length / particles[i].length
            };
            let bend = delta - previous * ratio;
            if !bend.is_finite() || !(ratio * ratio).is_finite() {
                return Err(HairError::Guide);
            }
            particles.push(Particle {
                length,
                ratio,
                bend,
                ..Particle::at(edge[1].position)
            });
            previous = delta;
        }
        Ok(Self {
            points: path.to_vec(),
            particles,
            root: Root {
                position: path[0].position,
                rotation: Quat::IDENTITY,
            },
        })
    }

    pub(super) fn reset(&mut self) {
        for (point, p) in self.points.iter_mut().zip(&mut self.particles) {
            point.position = p.rest;
            p.velocity = Vec3::ZERO;
        }
        self.root = Root {
            position: self.points[0].position,
            rotation: Quat::IDENTITY,
        };
    }

    // The constraint is the difference of adjacent unit tangents times
    // the current rest length. The first constraint is a root-frame spring.
    fn bend(&mut self, rotation: Quat, root_alpha: f32, bend_alpha: f32) {
        let x = &mut self.points;
        for (i, p) in self.particles.iter_mut().enumerate().skip(1) {
            let mut c = x[i].position - x[i - 1].position - rotation * p.bend;
            let a = 1. + p.ratio;
            let b = p.ratio;
            let mut weight = 1.;
            if i >= 2 {
                c -= (x[i - 1].position - x[i - 2].position) * b;
                weight += a * a;
            }
            if i >= 3 {
                weight += b * b;
            }
            let alpha = if i == 1 { root_alpha } else { bend_alpha };
            let impulse = -(c + p.lambda * alpha) / (weight + alpha);
            p.lambda += impulse;
            x[i].position += impulse;
            if i >= 2 {
                x[i - 1].position -= impulse * a;
            }
            if i >= 3 {
                x[i - 2].position += impulse * b;
            }
        }
    }

    // Share length corrections between free endpoints. On the last sweep
    // pin the already solved prefix for exact inextensibility.
    fn constrain(&mut self, colliders: &[Collider], last: bool) {
        for i in 1..self.points.len() {
            let origin = self.points[i - 1].position;
            let p = &self.particles[i];
            let delta = self.points[i].position - origin;
            let axis = delta.try_normalize().unwrap_or_else(|| {
                self.root.rotation * ((p.rest - self.particles[i - 1].rest) / p.length)
            });
            let correction = delta - axis * p.length;
            if last || i == 1 {
                self.points[i].position = origin + axis * p.length;
            } else {
                self.points[i - 1].position += correction * 0.5;
                self.points[i].position -= correction * 0.5;
            }
            let point = &mut self.points[i];
            for &collider in colliders {
                let (normal, depth) = match collider {
                    Collider::Plane { normal, offset } => {
                        (normal, offset + point.radius - normal.dot(point.position))
                    }
                    Collider::Sphere { center, radius } => {
                        let offset = point.position - center;
                        let normal = offset.try_normalize().unwrap_or_else(|| {
                            (self.particles[i].previous - center)
                                .try_normalize()
                                .unwrap_or(-axis)
                        });
                        (normal, radius + point.radius - offset.length())
                    }
                };
                if depth > 0. {
                    let push = normal * depth;
                    point.position += push;
                    if last {
                        point.position = collider.on_span(origin, point, self.particles[i].length);
                    }
                    self.particles[i].contact += push;
                }
            }
        }
    }
}

impl Collider {
    // Intersect the contact surface with the sphere swept by a segment
    // rotating about its fixed parent. Both intersections are circles.
    // Choose the nearest point on the circle. When unreachable, prefer
    // clearance over inextensibility (e.g. roots deep inside a collider).
    fn on_span(self, origin: Vec3, point: &StrandPoint, length: f32) -> Vec3 {
        let (axis, height) = match self {
            Self::Plane { normal, offset } => (normal, offset + point.radius - normal.dot(origin)),
            Self::Sphere { center, radius } => {
                let delta = origin - center;
                let Some(axis) = delta.try_normalize() else {
                    return point.position;
                };
                let distance = delta.length();
                let r = radius + point.radius;
                let height = ((r - distance) * (r + distance) - length * length) / (2. * distance);
                (axis, height)
            }
        };
        if height.abs() > length {
            return point.position;
        }
        let radius = ((length - height) * (length + height)).sqrt();
        let radial = (point.position - origin)
            .reject_from_normalized(axis)
            .try_normalize()
            .unwrap_or_else(|| axis.any_orthonormal_vector());
        origin + axis * height + radial * radius
    }
}

pub(super) struct Solver<'a> {
    settings: Settings,
    colliders: &'a [Collider],
    dt: f32,
    damping: f32,
    axial: f32,
    transverse: f32,
}

impl<'a> Solver<'a> {
    pub(super) fn new(settings: Settings, colliders: &'a [Collider], dt: f32) -> Self {
        let axial = (-0.5 * settings.drag * dt).exp();
        Self {
            settings,
            colliders,
            dt,
            axial,
            transverse: axial * axial,
            damping: (-settings.damping * dt).exp(),
        }
    }

    pub(super) fn advance(
        &self,
        guides: &mut [Guide],
        targets: Option<&[Root]>,
        clumps: &mut [super::clump::Bundle],
        contacts: Option<super::FiberContacts>,
        scratch: &mut super::contact::Workspace,
    ) -> Result<super::ContactStats, HairError> {
        let s = self.settings;
        let dt2 = self.dt * self.dt;
        let mut stats = super::ContactStats::default();
        // All fibres must reach the same time before projecting a pair.
        for step in 1..=s.substeps {
            for (i, guide) in guides.iter_mut().enumerate() {
                let start = scratch.roots[i];
                self.predict(guide, step, start, targets.map_or(start, |roots| roots[i]));
            }
            for clump in clumps.iter_mut() {
                clump.reset();
            }
            if contacts.is_some() {
                scratch.build(guides)?;
            }
            for j in 0..s.iterations {
                let last = j + 1 == s.iterations;
                for guide in guides.iter_mut() {
                    guide.bend(
                        guide.root.rotation,
                        s.root_compliance / dt2,
                        s.bend_compliance / dt2,
                    );
                }
                for clump in clumps.iter_mut() {
                    clump.project(guides, dt2, contacts.map_or(0., |c| c.gap));
                }
                for guide in guides.iter_mut() {
                    guide.constrain(self.colliders, last && contacts.is_none());
                }
                if let Some(options) = contacts {
                    scratch.project(guides, options, &mut stats)?;
                }
            }
            if let Some(options) = contacts {
                // Keep the final span lengths exact. Revisit contacts after
                // the first root-to-tip projection changes neighbouring spans.
                for guide in guides.iter_mut() {
                    guide.constrain(self.colliders, true);
                }
                scratch.project(guides, options, &mut stats)?;
                for guide in guides.iter_mut() {
                    guide.constrain(self.colliders, true);
                }
            }
            for guide in guides.iter_mut() {
                self.finish(guide)?;
            }
        }
        Ok(stats)
    }

    fn predict(&self, guide: &mut Guide, step: u16, start: Root, target: Root) {
        let s = self.settings;
        let dt = self.dt;
        let t = f32::from(step) / f32::from(s.substeps);
        guide.root = if step == s.substeps || target == start {
            target
        } else {
            Root {
                position: start.position.lerp(target.position, t),
                rotation: start.rotation.slerp(target.rotation, t),
            }
        };
        // Read old tangents tip first so all forces use the same pose.
        for i in (1..guide.points.len()).rev() {
            let point = &mut guide.points[i];
            let particle = &mut guide.particles[i];
            particle.previous = point.position;
            particle.lambda = Vec3::ZERO;
            particle.repair = Vec3::ZERO;
            particle.contact = Vec3::ZERO;
            let tangent = (particle.previous - guide.points[i - 1].position).normalize_or_zero();
            let relative = particle.velocity - s.wind;
            let axial = tangent * relative.dot(tangent);
            let velocity =
                s.wind + relative * self.transverse + axial * (self.axial - self.transverse);
            guide.points[i].position += (velocity * self.damping + s.gravity * dt) * dt;
        }
        guide.particles[0].previous = guide.points[0].position;
        guide.points[0].position = guide.root.position;
    }

    fn finish(&self, guide: &mut Guide) -> Result<(), HairError> {
        let s = self.settings;
        let dt = self.dt;
        for (i, particle) in guide.particles.iter_mut().enumerate().skip(1) {
            let mut v = (guide.points[i].position - particle.previous - particle.repair) / dt;
            if let Some(n) = particle.contact.try_normalize() {
                let speed = n.dot(v);
                let tangent = v - n * speed;
                let slip = tangent.length();
                let friction = s.friction * particle.contact.length() / dt;
                v = n * speed.max(0.) + tangent.normalize_or_zero() * (slip - friction).max(0.);
            }
            if !v.is_finite() || guide.points[i].position == guide.points[i - 1].position {
                return Err(HairError::Diverged);
            }
            particle.velocity = v;
        }
        Ok(())
    }
}

//! Sequential impulses with accumulated Coulomb friction and separate
//! positional correction, following Bloodshot's sim/rigid/solver.
use super::{
    Body, Impact, Mat3, Quat, RigidError, Shape, Vec3, World, ccd,
    collision::{self, Bounds, Contact},
    convex, mesh,
};

#[derive(Clone, Copy)]
struct Mobility {
    mass_inv: f32,
    inertia_inv: Mat3,
}

impl Mobility {
    const FIXED: Self = Self {
        mass_inv: 0.,
        inertia_inv: Mat3::ZERO,
    };

    fn new(world: &World, body: Body) -> Self {
        let basis = Mat3::from_quat(body.rotation);
        Self {
            mass_inv: body.mass.recip(),
            inertia_inv: basis * inverse_inertia(world, body) * basis.transpose(),
        }
    }
}

pub(super) fn events(world: &World, state: &mut [Body], tick: u64) {
    for (body, initial) in state.iter_mut().zip(&world.bodies) {
        if tick == 0 {
            body.velocity = Vec3::ZERO;
            body.angular_velocity = Vec3::ZERO;
        }
        if body.mass > 0. && world.tick(body.release) == u128::from(tick) {
            body.velocity = initial.velocity;
            body.angular_velocity = initial.angular_velocity;
        }
    }
    for kick in &world.impulses {
        if world.tick(kick.time) != u128::from(tick) {
            continue;
        }
        let b = &mut state[kick.body];
        let r = b.rotation * kick.offset;
        b.velocity += kick.impulse / b.mass;
        b.angular_velocity += Mobility::new(world, *b).inertia_inv * r.cross(kick.impulse);
    }
}

pub(super) fn inverse_inertia(world: &World, body: Body) -> Mat3 {
    match body.shape {
        Shape::Convex(id) => world.hulls[id.0].inverse * body.mass.recip(),
        Shape::Mesh(id) => world.solids[id.0].inverse * body.mass.recip(),
        _ => Mat3::from_diagonal(body.inertia().recip()),
    }
}

pub(super) fn mobility(world: &World, body: Body, tick: u64) -> (f32, Mat3) {
    let m = if body.mass > 0. && u128::from(tick) >= world.tick(body.release) {
        Mobility::new(world, body)
    } else {
        Mobility::FIXED
    };
    (m.mass_inv, m.inertia_inv)
}

fn advance(world: &World, body: &mut Body, gravity: Vec3, dt: f32) {
    body.position += (body.velocity + gravity * (0.5 * dt)) * dt;
    body.velocity += gravity * dt;
    // In free flight angular momentum, rather than angular velocity,
    // is fixed in world space for an asymmetric solid.
    let q = body.rotation;
    let inertia = match body.shape {
        Shape::Convex(id) => world.hulls[id.0].inertia * body.mass,
        Shape::Mesh(id) => world.solids[id.0].inertia * body.mass,
        _ => Mat3::from_diagonal(body.inertia()),
    };
    let inverse = inverse_inertia(world, *body);
    let momentum = q * (inertia * (q.conjugate() * body.angular_velocity));
    let spin = |r: Quat| r * (inverse * (r.conjugate() * momentum));
    let mid = Quat::from_scaled_axis(body.angular_velocity * (0.5 * dt)) * q;
    body.rotation = (Quat::from_scaled_axis(spin(mid) * dt) * q).normalize();
    body.angular_velocity = spin(body.rotation);
}

#[derive(Default, Clone, Copy)]
struct Velocity {
    linear: Vec3,
    angular: Vec3,
}

impl Velocity {
    fn at(self, r: Vec3) -> Vec3 {
        self.linear + self.angular.cross(r)
    }
    fn apply(&mut self, m: Mobility, r: Vec3, j: Vec3) {
        self.linear += j * m.mass_inv;
        self.angular += m.inertia_inv * r.cross(j);
    }
}

struct Constraint {
    a: usize,
    b: usize,
    ra: Vec3,
    rb: Vec3,
    normal: Vec3,
    normal_mass: f32,
    bounce: f32,
    friction: f32,
    correction: f32,
    accumulated: f32,
    tangent: Vec3,
    split: f32,
}

impl Constraint {
    fn new(hit: Contact, body: &[Body], m: &[Mobility], v: &[Velocity], dt: f32) -> Self {
        let Contact {
            a,
            b,
            normal,
            point,
            depth,
        } = hit;
        let ra = point - body[a].position;
        let rb = point - body[b].position;
        let closing = (v[b].at(rb) - v[a].at(ra)).dot(normal);
        let bounce = if closing > 0.5 {
            closing * body[a].restitution.max(body[b].restitution)
        } else {
            0.
        };
        let mut c = Self {
            a,
            b,
            ra,
            rb,
            normal,
            bounce,
            normal_mass: 0.,
            friction: (body[a].friction * body[b].friction).sqrt(),
            correction: 0.65 * (depth - 1e-5).max(0.) / dt,
            accumulated: 0.,
            tangent: Vec3::ZERO,
            split: 0.,
        };
        c.normal_mass = c.effective_mass(m, normal);
        c
    }

    fn effective_mass(&self, m: &[Mobility], axis: Vec3) -> f32 {
        let term = |i: usize, r: Vec3| {
            let arm = r.cross(axis);
            m[i].mass_inv + arm.dot(m[i].inertia_inv * arm)
        };
        (term(self.a, self.ra) + term(self.b, self.rb)).recip()
    }

    fn relative(&self, v: &[Velocity]) -> Vec3 {
        v[self.a].at(self.ra) - v[self.b].at(self.rb)
    }

    fn impulse(&self, v: &mut [Velocity], m: &[Mobility], j: Vec3) {
        v[self.a].apply(m[self.a], self.ra, j);
        v[self.b].apply(m[self.b], self.rb, -j);
    }

    fn solve(&mut self, v: &mut [Velocity], pseudo: &mut [Velocity], m: &[Mobility]) {
        let n = self.normal;
        let change = (self.bounce - self.relative(v).dot(n)) * self.normal_mass;
        let total = (self.accumulated + change).max(0.);
        self.impulse(v, m, n * (total - self.accumulated));
        self.accumulated = total;

        // Project the total tangential impulse onto a disk, so friction
        // capacity is independent of the chosen tangent basis.
        let speed = self.relative(v);
        let slide = speed - n * speed.dot(n);
        if let Some(t) = slide.try_normalize() {
            let desired = self.tangent - slide * self.effective_mass(m, t);
            let limited = desired.clamp_length_max(self.friction * total);
            self.impulse(v, m, limited - self.tangent);
            self.tangent = limited;
        }

        // Resolve overlap without injecting translational or rotational
        // kinetic energy. Pseudo velocities are discarded at tick end.
        let change = (self.correction - self.relative(pseudo).dot(n)) * self.normal_mass;
        let total = (self.split + change).max(0.);
        self.impulse(pseudo, m, n * (total - self.split));
        self.split = total;
    }
}

#[derive(Default)]
pub(super) struct Scratch {
    remaining_sweeps: u32,
    mobility: Vec<Mobility>,
    velocity: Vec<Velocity>,
    pseudo: Vec<Velocity>,
    bounds: Vec<Bounds>,
    geometry: mesh::Cache,
    pub impacts: Vec<Impact>,
    contacts: Vec<Contact>,
    constraints: Vec<Constraint>,
}

impl Scratch {
    fn begin(&mut self, world: &World) -> Result<(), RigidError> {
        self.impacts.clear();
        self.remaining_sweeps = world.ccd.map_or(0, |c| u32::from(c.max_substeps));
        self.geometry.remaining = world.mesh_test_limit;
        self.geometry.initialize(world)
    }

    pub fn step(
        &mut self,
        world: &World,
        bodies: &mut [Body],
        tick: u64,
    ) -> Result<(), RigidError> {
        let dt = 1. / f32::from(world.ticks_per_second);
        match world.ccd {
            Some(options) => self.continuous(world, bodies, tick, options, 1.)?,
            None => {
                self.begin(world)?;
                self.integrate(world, bodies, tick, dt, dt, 1.)?;
            }
        }
        events(world, bodies, tick + 1);
        if bodies.iter().any(|b| !b.finite()) {
            return Err(RigidError::Diverged);
        }
        Ok(())
    }

    pub fn continuous(
        &mut self,
        world: &World,
        bodies: &mut [Body],
        tick: u64,
        options: ccd::CcdOptions,
        fraction: f32,
    ) -> Result<(), RigidError> {
        self.sweep(world, bodies, tick, options, 0.0..1.0, f64::from(fraction))
    }

    /// Split a rigid tick at pressure solves while keeping the collision
    /// budget, event clock and contact times on the original tick grid.
    pub fn slice(
        &mut self,
        world: &World,
        bodies: &mut [Body],
        tick: u64,
        interval: std::ops::Range<f64>,
    ) -> Result<(), RigidError> {
        if let Some(options) = world.ccd {
            let end = interval.end;
            return self.sweep(world, bodies, tick, options, interval, end);
        }
        if interval.start == 0. {
            self.begin(world)?;
        }
        let dt = ((interval.end - interval.start) / f64::from(world.ticks_per_second)) as f32;
        self.integrate(world, bodies, tick, dt, dt, interval.end)
    }

    fn sweep(
        &mut self,
        world: &World,
        bodies: &mut [Body],
        tick: u64,
        options: ccd::CcdOptions,
        interval: std::ops::Range<f64>,
        fraction: f64,
    ) -> Result<(), RigidError> {
        let step = 1. / f32::from(world.ticks_per_second);
        let end = f64::from(step) * interval.end;
        let target = f64::from(step) * fraction;
        // Resolve pre-existing contacts, including touching parts launched
        // by an impulse at this tick's start, before any sweep.
        if interval.start == 0. {
            self.begin(world)?;
        }
        let mut elapsed = f64::from(step) * interval.start;
        let duration = (end - elapsed) as f32;
        self.integrate(world, bodies, tick, 0., duration, interval.start)?;
        while self.remaining_sweeps > 0 {
            self.remaining_sweeps -= 1;
            // Use the same look-ahead even for a fractional seek. The seek
            // only shortens the final integration, never the sweep itself.
            let horizon = (end - elapsed) as f32;
            let dt = ccd::interval(
                world,
                bodies,
                tick,
                options,
                horizon,
                &mut self.geometry,
                &mut self.bounds,
            )?;
            let finish = dt >= horizon || f64::from(dt) >= target - elapsed;
            let advance = if finish {
                (target - elapsed) as f32
            } else {
                dt
            };
            if advance <= 0. || !advance.is_finite() {
                return Err(RigidError::CcdBudget);
            }
            self.integrate(
                world,
                bodies,
                tick,
                advance,
                duration,
                (elapsed + f64::from(advance)) / f64::from(step),
            )?;
            if finish {
                return Ok(());
            }
            elapsed += f64::from(dt);
        }
        Err(RigidError::CcdBudget)
    }

    fn integrate(
        &mut self,
        world: &World,
        bodies: &mut [Body],
        tick: u64,
        advance_dt: f32,
        dt: f32,
        fraction: f64,
    ) -> Result<(), RigidError> {
        self.mobility.clear();
        self.velocity.clear();
        self.pseudo.clear();
        for body in bodies.iter_mut() {
            let free = body.mass > 0. && u128::from(tick) >= world.tick(body.release);
            if free && advance_dt > 0. {
                advance(world, body, world.gravity, advance_dt);
            }
            if !body.finite() {
                return Err(RigidError::Diverged);
            }
            self.mobility.push(if free {
                Mobility::new(world, *body)
            } else {
                Mobility::FIXED
            });
            self.velocity.push(Velocity {
                linear: body.velocity,
                angular: body.angular_velocity,
            });
            self.pseudo.push(Velocity::default());
        }
        self.detect(world, bodies)?;
        if world.ccd.is_some() {
            self.geometry.touching.clear();
            self.geometry.touching.extend(
                self.contacts
                    .iter()
                    .map(|hit| (hit.a.min(hit.b), hit.a.max(hit.b))),
            );
        }
        self.constraints.clear();
        self.constraints.extend(
            self.contacts
                .iter()
                .map(|&c| Constraint::new(c, bodies, &self.mobility, &self.velocity, dt)),
        );
        for _ in 0..world.iterations {
            for c in &mut self.constraints {
                c.solve(&mut self.velocity, &mut self.pseudo, &self.mobility);
            }
        }
        let hz = u64::from(world.ticks_per_second);
        let ns = (((tick % hz) as f64 + fraction) * 1e9 / hz as f64).round() as u32;
        let time = std::time::Duration::new(tick / hz, ns);
        for (hit, constraint) in self.contacts.iter().zip(&self.constraints) {
            if constraint.accumulated > 0. || hit.depth > 0. {
                self.impacts.push(Impact {
                    time,
                    a: hit.a,
                    b: (hit.b < world.bodies.len()).then_some(hit.b),
                    point: hit.point,
                    normal: hit.normal,
                    depth: hit.depth,
                    normal_impulse: constraint.accumulated,
                    friction_impulse: constraint.tangent,
                });
            }
        }
        for (i, body) in bodies.iter_mut().enumerate() {
            if self.mobility[i].mass_inv == 0. {
                continue;
            }
            body.velocity = self.velocity[i].linear;
            body.angular_velocity = self.velocity[i].angular;
            body.position += self.pseudo[i].linear * dt;
            body.rotation =
                (Quat::from_scaled_axis(self.pseudo[i].angular * dt) * body.rotation).normalize();
        }
        if bodies.iter().any(|b| !b.finite()) {
            return Err(RigidError::Diverged);
        }
        Ok(())
    }

    fn detect(&mut self, world: &World, bodies: &[Body]) -> Result<(), RigidError> {
        let count = world.bodies.len();
        self.bounds.clear();
        self.contacts.clear();
        for (i, &body) in bodies[..count].iter().enumerate() {
            let bounds = self.geometry.bounds(world, i, body);
            if let Some(floor) = world.floor
                && self.mobility[i].mass_inv > 0.
                && bounds.min.y <= floor.height
            {
                if let Shape::Mesh(_) = body.shape {
                    self.geometry
                        .floor(world, i, body, floor.height, &mut self.contacts);
                } else if let Shape::Convex(_) = body.shape {
                    self.geometry.poses[i].as_ref().unwrap().floor(
                        i,
                        count,
                        floor.height,
                        &mut self.contacts,
                    );
                } else {
                    collision::floor(i, count, body, floor.height, &mut self.contacts);
                }
            }
            self.bounds.push(mesh::pair_bounds(world, body, bounds));
        }
        // Sweep along X, with insertion index as a deterministic tie-breaker.
        self.bounds
            .sort_unstable_by(|a, b| a.min.x.total_cmp(&b.min.x).then(a.index.cmp(&b.index)));
        for (i, a) in self.bounds.iter().enumerate() {
            for b in &self.bounds[i + 1..] {
                if b.min.x > a.max.x {
                    break;
                }
                if a.max.y < b.min.y || a.max.z < b.min.z || b.max.y < a.min.y || b.max.z < a.min.z
                {
                    continue;
                }
                if self.mobility[a.index].mass_inv + self.mobility[b.index].mass_inv > 0. {
                    if matches!(bodies[a.index].shape, Shape::Mesh(_))
                        || matches!(bodies[b.index].shape, Shape::Mesh(_))
                    {
                        self.geometry
                            .pair(world, a.index, b.index, bodies, &mut self.contacts)?;
                    } else if matches!(bodies[a.index].shape, Shape::Convex(_))
                        || matches!(bodies[b.index].shape, Shape::Convex(_))
                    {
                        convex::pair(
                            a.index,
                            b.index,
                            bodies,
                            &self.geometry.poses,
                            &mut self.contacts,
                        );
                    } else {
                        collision::pair(a.index, b.index, bodies, &mut self.contacts);
                    }
                }
            }
        }
        Ok(())
    }
}

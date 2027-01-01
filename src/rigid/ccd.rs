//! Swept collision intervals, adapted from Bloodshot's sim/rigid/ccd.
//! The broad phase sweeps both bodies. The narrow phase uses their
//! relative velocity, so the result is independent of insertion order.
use super::rotation::Path;
use super::{Body, RigidError, Shape, World, collision::Bounds, convex::Posed, mesh};
use glam::{DVec3, Vec3};

/// Continuous collision detection settings for [`World::ccd`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CcdOptions {
    /// Bound the number of advances in one clock tick, including impacts.
    /// Exceeding the bound returns [`super::RigidError::CcdBudget`].
    pub max_substeps: u16,
    /// Limits free-flight angular intervals (radians) and gravitational
    /// chord error (as a fraction of each moving shape's inradius).
    /// Range (0, 0.5]. Smaller values improve fast rotation at extra cost.
    pub motion_fraction: f32,
}

impl Default for CcdOptions {
    fn default() -> Self {
        Self {
            max_substeps: 256,
            motion_fraction: 0.2,
        }
    }
}

impl CcdOptions {
    pub(super) fn valid(self) -> bool {
        self.max_substeps > 0 && self.motion_fraction > 0. && self.motion_fraction <= 0.5
    }
}

fn free(world: &World, body: Body, tick: u64) -> bool {
    body.mass > 0. && world.tick(body.release) <= u128::from(tick)
}

fn radii(world: &World, shape: Shape) -> (f32, f32) {
    match shape {
        Shape::Sphere { radius } => (radius, 0.), // Spin cannot move a sphere's surface.
        Shape::Box { half } => (half.min_element(), half.length()),
        Shape::Mesh(id) => {
            let solid = &world.solids[id.0];
            (solid.inner, solid.outer)
        }
        Shape::Convex(id) => {
            let hull = &world.hulls[id.0];
            (hull.inner, hull.outer)
        }
    }
}

/// First downward crossing of h + vt + at²/2 = 0. The upward branch
/// handles a previous bounce even if contact roundoff left a tiny overlap.
fn floor_time(height: f32, velocity: f32, acceleration: f32) -> Option<f64> {
    let (h, v, a) = (
        f64::from(height.max(0.)),
        f64::from(velocity),
        f64::from(acceleration),
    );
    let disc = v * v - 2. * a * h;
    if disc <= 0. {
        return None;
    }
    if v > 0. {
        return (a < 0.).then(|| (-v - disc.sqrt()) / a);
    }
    (h > 0.).then(|| 2. * h / (disc.sqrt() - v))
}

/// First entry of a translating point into a ball. Orthogonally projecting
/// both vectors onto an edge's normal plane also gives a cylinder cast.
fn ball_time(offset: DVec3, velocity: DVec3, radius: f64) -> Option<f64> {
    let c = offset.length_squared() - radius * radius;
    let b = offset.dot(velocity);
    if c <= 0. || b >= 0. {
        return None;
    }
    let disc = b * b - velocity.length_squared() * c;
    (disc > 0.).then(|| c / (-b + disc.sqrt()))
}

/// Exact linear sweep against the rounded Minkowski boundary. Offsetting
/// only the face planes would create false hits near a finite edge or corner.
fn sphere_poly(center: Vec3, radius: f32, velocity: DVec3, poly: &Posed) -> Option<f64> {
    if poly.sphere(center, radius).is_some() {
        return None;
    }
    let p = center.as_dvec3();
    let r = f64::from(radius);
    let mut best = f64::INFINITY;
    for (i, normal) in poly.normals().iter().enumerate() {
        let n = normal.as_dvec3().normalize();
        let approach = -n.dot(velocity);
        if approach <= 0. {
            continue;
        }
        let mut prev = poly.polygon(i).last()?.as_dvec3();
        let time = ((p - prev).dot(n) - r) / approach;
        if time <= 0. || time >= best {
            continue;
        }
        let hit = p + velocity * time - n * r;
        let inside = poly.polygon(i).all(|v| {
            let q = v.as_dvec3();
            let keep = (q - prev).cross(hit - prev).dot(n) >= 0.;
            prev = q;
            keep
        });
        if inside {
            best = time;
        }
    }
    for [a, b] in poly.edges() {
        let edge = b.as_dvec3() - a.as_dvec3();
        let offset = p - a.as_dvec3();
        let direction = edge.normalize();
        let project = |v: DVec3| v - direction * v.dot(direction);
        if let Some(time) = ball_time(project(offset), project(velocity), r)
            && time < best
        {
            let along = (offset + velocity * time).dot(edge);
            if (0.0..=edge.length_squared()).contains(&along) {
                best = time;
            }
        }
    }
    for &v in poly.points() {
        if let Some(time) = ball_time(p - v.as_dvec3(), velocity, r) {
            best = best.min(time);
        }
    }
    best.is_finite().then_some(best)
}

fn projection(poly: &Posed, axis: DVec3) -> (f64, f64) {
    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
    for &point in poly.points() {
        let x = point.as_dvec3().dot(axis);
        min = min.min(x);
        max = max.max(x);
    }
    (min, max)
}

/// Intersect the projection-overlap intervals for every face normal and
/// every edge cross product. These axes are complete for translating convex
/// polyhedra with fixed orientation, including skew edge-edge contact.
fn poly_time(a: &Posed, b: &Posed, velocity: DVec3) -> Option<f64> {
    let (mut enter, mut exit) = (0f64, f64::INFINITY);
    let mut overlap = |axis: DVec3| {
        let (a0, a1) = projection(a, axis);
        let (b0, b1) = projection(b, axis);
        let speed = velocity.dot(axis);
        if speed == 0. {
            return a1 >= b0 && b1 >= a0;
        }
        let x = (b0 - a1) / speed;
        let y = (b1 - a0) / speed;
        enter = enter.max(x.min(y));
        exit = exit.min(x.max(y));
        enter < exit
    };
    for n in a.normals().iter().chain(b.normals()) {
        if !overlap(n.as_dvec3()) {
            return None;
        }
    }
    for [p, q] in a.edges() {
        let u = q.as_dvec3() - p.as_dvec3();
        for [r, s] in b.edges() {
            let v = s.as_dvec3() - r.as_dvec3();
            let axis = u.cross(v);
            if axis.length_squared() > 1e-24 * u.length_squared() * v.length_squared()
                && !overlap(axis)
            {
                return None;
            }
        }
    }
    // Overlap at the start belongs to the ordinary manifold solver.
    (enter > 0.).then_some(enter)
}

fn pair_time(
    a: Body,
    b: Body,
    va: Vec3,
    vb: Vec3,
    pa: Option<&Posed>,
    pb: Option<&Posed>,
) -> Option<f64> {
    let velocity = va.as_dvec3() - vb.as_dvec3();
    if velocity == DVec3::ZERO {
        return None;
    }
    match (a.shape, b.shape) {
        (Shape::Sphere { radius: r }, Shape::Sphere { radius: s }) => ball_time(
            a.position.as_dvec3() - b.position.as_dvec3(),
            velocity,
            f64::from(r) + f64::from(s),
        ),
        (Shape::Sphere { radius }, _) => sphere_poly(a.position, radius, velocity, pb?),
        (_, Shape::Sphere { radius }) => sphere_poly(b.position, radius, -velocity, pa?),
        _ => poly_time(pa?, pb?, velocity),
    }
}

/// Move just inside the contact envelope so that f32 manifold clipping
/// sees a face hit on both sides of a rounding boundary. The extra travel
/// is capped by a small fraction of the narrower body's support radius.
fn contact_step(time: f64, speed: f32, scale: f32, radius: f32) -> f32 {
    let t = time as f32;
    if speed == 0. {
        return t;
    }
    let contact_margin = (8. * f32::EPSILON * (scale + speed * t)).min(0.0001 * radius);
    t + contact_margin / speed
}

/// Return the earliest impact or the end of a bounded motion interval.
/// Integration and the friction/restitution solve run before we sweep the
/// remaining time again, so one contact can redirect the next sweep.
pub(super) fn interval(
    world: &World,
    bodies: &[Body],
    tick: u64,
    options: CcdOptions,
    remaining: f32,
    cache: &mut mesh::Cache,
    bounds: &mut Vec<Bounds>,
) -> Result<f32, RigidError> {
    let bodies = &bodies[..world.bodies.len()];
    let mut horizon = remaining;
    let gravity = world.gravity.length();
    for &b in bodies {
        if !free(world, b, tick) {
            continue;
        }
        let (inner, outer) = radii(world, b.shape);
        let tolerance = inner * options.motion_fraction;
        let turn = b.angular_velocity.length();
        if outer > 0. && turn > 0. {
            // The query follows the arc itself. Thin blades therefore do
            // not require one integration step per fraction of thickness.
            horizon = horizon.min(options.motion_fraction / turn);
            let path = Path::new(world, b, world.gravity, horizon);
            if path.speed > f64::from(options.motion_fraction) {
                horizon *= (f64::from(options.motion_fraction) / path.speed) as f32;
            }
        }
        // A parabolic arc deviates from its chord by at most |g| dt² / 8.
        if gravity > 0. {
            horizon = horizon.min((8. * tolerance / gravity).sqrt());
        }
    }
    let velocity = |b: Body| {
        if free(world, b, tick) {
            b.velocity + world.gravity * (0.5 * horizon)
        } else {
            Vec3::ZERO
        }
    };
    let path = |b: Body| {
        Path::new(
            world,
            b,
            if free(world, b, tick) {
                world.gravity
            } else {
                Vec3::ZERO
            },
            horizon,
        )
    };
    let spinning =
        |b: Body| !matches!(b.shape, Shape::Sphere { .. }) && b.angular_velocity != Vec3::ZERO;
    let mut earliest = horizon;
    bounds.clear();
    for (i, &b) in bodies.iter().enumerate() {
        let mut swept = cache.bounds(world, i, b);
        if free(world, b, tick) {
            let (inner, outer) = radii(world, b.shape);
            if let Some(floor) = world.floor
                && spinning(b)
            {
                let trajectory = path(b);
                if b.position.y
                    - outer
                    - velocity(b).y.abs() * horizon
                    - gravity * horizon * horizon * 0.125
                    <= floor.height
                    && let Some(time) = cache.rotating_floor(i, &trajectory, floor.height)?
                {
                    earliest = earliest.min(time as f32 * horizon);
                }
            } else if let Some(floor) = world.floor
                && let Some(time) =
                    floor_time(swept.min.y - floor.height, b.velocity.y, world.gravity.y)
                && time < f64::from(earliest)
            {
                let speed = (b.velocity.y + world.gravity.y * time as f32).abs();
                earliest =
                    earliest.min(contact_step(time, speed, b.position.y.abs() + inner, inner));
            }
            let delta = velocity(b) * horizon;
            let margin = Vec3::splat(
                outer
                    * if spinning(b) {
                        path(b).speed as f32
                    } else {
                        0.
                    }
                    + gravity * horizon * horizon * 0.125,
            );
            swept.min += delta.min(Vec3::ZERO) - margin;
            swept.max += delta.max(Vec3::ZERO) + margin;
        }
        bounds.push(mesh::pair_bounds(world, b, swept));
    }
    bounds.sort_unstable_by(|a, b| a.min.x.total_cmp(&b.min.x).then(a.index.cmp(&b.index)));
    for (k, a) in bounds.iter().enumerate() {
        for b in &bounds[k + 1..] {
            if b.min.x > a.max.x {
                break;
            }
            if a.max.y < b.min.y || b.max.y < a.min.y || a.max.z < b.min.z || b.max.z < a.min.z {
                continue;
            }
            let (i, j) = (a.index, b.index);
            let (left, right) = (bodies[i], bodies[j]);
            // CCD finds *entry*. Once these parts share a manifold,
            // grazing features within it can change ownership arbitrarily
            // often. Refresh a rotating support at the next bounded
            // angular interval, then resume sweeps after separation.
            if (spinning(left) || spinning(right)) && cache.touching.contains(&(i.min(j), i.max(j)))
            {
                continue;
            }
            let (va, vb) = (velocity(left), velocity(right));
            if !free(world, left, tick) && !free(world, right, tick) {
                continue;
            }
            if matches!(left.shape, Shape::Mesh(_))
                || matches!(right.shape, Shape::Mesh(_))
                || spinning(left)
                || spinning(right)
            {
                if let Some(time) =
                    cache.time(world, bodies, [i, j], [path(left), path(right)], horizon)?
                {
                    earliest = earliest.min(time as f32);
                }
                continue;
            }
            let hit = pair_time(
                left,
                right,
                va,
                vb,
                cache.poses[i].as_ref(),
                cache.poses[j].as_ref(),
            );
            if let Some(time) = hit
                && time < f64::from(earliest)
            {
                let scale = left.position.abs().max(right.position.abs()).max_element();
                let radius = radii(world, left.shape).0.min(radii(world, right.shape).0);
                earliest = earliest.min(contact_step(
                    time,
                    (va - vb).length(),
                    scale + radius,
                    radius,
                ));
            }
        }
    }
    Ok(earliest)
}

#[cfg(test)]
mod tests;

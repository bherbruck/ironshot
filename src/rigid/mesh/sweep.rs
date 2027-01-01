use super::{
    Body, Cache, DVec3, RigidError, Shape, Vec3, World,
    boundary::Region,
    ccd::{self, Motion},
    margin,
};

fn stationary(point: DVec3) -> Motion {
    Motion {
        start: point,
        end: point,
    }
}

/// Approximate curved trajectories with chords in the target's local
/// frame. Both rotations contribute, even at zero relative translation.
fn relative(left: Body, right: Body, velocity: Vec3, dt: f32) -> impl Fn(DVec3) -> Motion {
    let a = left.rotation.as_dquat().normalize();
    let b = right.rotation.as_dquat().normalize().conjugate();
    let at = glam::DQuat::from_scaled_axis(left.angular_velocity.as_dvec3() * f64::from(dt)) * a;
    let bt = b * glam::DQuat::from_scaled_axis(-right.angular_velocity.as_dvec3() * f64::from(dt));
    let start = left.position.as_dvec3() - right.position.as_dvec3();
    let end = start + velocity.as_dvec3() * f64::from(dt);
    move |p| Motion {
        start: b * (a * p + start),
        end: bt * (at * p + end),
    }
}

impl Cache {
    pub fn time(
        &mut self,
        world: &World,
        bodies: &[Body],
        ids: [usize; 2],
        relative_velocity: Vec3,
        horizon: f32,
    ) -> Result<Option<f64>, RigidError> {
        let mut best = f64::INFINITY;
        let [i, j] = ids;
        let tolerance = 0.25 * f64::from(margin(world, bodies[i]).max(margin(world, bodies[j])));
        // Stop in the outer half of the manifold tolerance. If two
        // aligned corners enter before resolution, the closest point
        // switches to the adjacent side wall, losing the impact axis.
        let skin = f64::from(world.mesh_margin) + tolerance * 2.;
        let mut record = |hit: Option<ccd::Hit>| {
            // The manifold solver already processed contacts at time zero.
            if let Some(hit) = hit
                && hit.time > 0.
            {
                best = best.min(hit.time);
            }
        };
        for (a, b, velocity) in [(i, j, relative_velocity), (j, i, -relative_velocity)] {
            let Some(target) = &self.surfaces[b] else {
                continue;
            };
            let motion = relative(bodies[a], bodies[b], velocity, horizon);
            let mut vertex = |p: DVec3, radius: f64| -> Result<(), RigidError> {
                let m = motion(p);
                let query = Region::around([m.start, m.end], radius + tolerance);
                target.visit(query, &mut self.remaining, |_, tri| {
                    record(ccd::sweep(
                        [m],
                        tri.map(stationary),
                        radius,
                        tolerance,
                        ccd::point_face,
                    ));
                })
            };
            if let Shape::Sphere { radius } = bodies[a].shape {
                vertex(DVec3::ZERO, skin + f64::from(radius))?;
                continue;
            }
            let Some(source) = &self.surfaces[a] else {
                continue;
            };
            for &p in &source.points {
                vertex(p, skin)?;
            }
            // Only one directed query is needed for edge pairs.
            if a != i {
                continue;
            }
            for &(ids, _) in &source.edges {
                let edge = ids.map(|k| motion(source.points[k]));
                let query = Region::around(
                    [edge[0].start, edge[0].end, edge[1].start, edge[1].end],
                    skin + tolerance,
                );
                target.visit(query, &mut self.remaining, |face, tri| {
                    for k in 0..3 {
                        if !face.ridges[k] {
                            continue;
                        }
                        let side = [tri[k], tri[(k + 1) % 3]].map(stationary);
                        record(ccd::sweep(edge, side, skin, tolerance, ccd::edge_edge));
                    }
                })?;
            }
        }
        Ok(best.is_finite().then_some(best * f64::from(horizon)))
    }
}

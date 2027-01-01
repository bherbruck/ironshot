//! Sweep vertices against triangles and pairs of sharp edges on their
//! actual rotating trajectories. Only the BVH query uses a padded chord.
use super::{Cache, DVec3, RigidError, Shape, World, boundary::Region, ccd, margin};
use crate::rigid::{Body, rotation::Path};
use ccd::curve::{self, Crossing};

struct Query<'a> {
    a: &'a Path,
    b: &'a Path,
    skin: f64,
    epsilon: f64,
    overstep: f64,
    first: f64,
    unresolved: bool,
}

impl Query<'_> {
    fn test<const A: usize, const B: usize>(
        &mut self,
        x: [DVec3; A],
        y: [DVec3; B],
        radius: f64,
        witness: impl Fn([DVec3; A], [DVec3; B]) -> (DVec3, DVec3),
    ) {
        let reach = |p: &[DVec3]| p.iter().map(|v| v.length()).fold(0., f64::max);
        let (rx, ry) = (reach(&x), reach(&y));
        let acceleration = |n| self.a.acceleration(rx, n) + self.b.acceleration(ry, n);
        let sampled = |t| {
            let (a, b) = (self.a.at(t), self.b.at(t));
            (x.map(|p| a.point(p)), y.map(|p| b.point(p)))
        };
        match curve::sweep(
            sampled,
            acceleration,
            self.skin + radius,
            self.epsilon,
            witness,
        ) {
            Ok(Some(Crossing { time, closing, .. })) if time > 0. && closing > 0. => {
                // Analytic box/hull contacts require a small overlap.
                // Triangle manifolds already have a rounding envelope.
                let pad = (self.overstep / closing).min(1e-3);
                self.first = self.first.min(time + pad);
            }
            Err(safe) if safe > 0. => self.first = self.first.min(safe),
            Err(_) => self.unresolved = true,
            _ => {}
        }
    }
}

impl Cache {
    pub fn time(
        &mut self,
        world: &World,
        bodies: &[Body],
        [i, j]: [usize; 2],
        paths: [Path; 2],
        horizon: f32,
    ) -> Result<Option<f64>, RigidError> {
        let [left, right] = &paths;
        let slop = f64::from(margin(world, bodies[i]).max(margin(world, bodies[j])));
        let scale = left
            .start
            .center
            .abs()
            .max(right.start.center.abs())
            .max_element()
            .max(1e-3);
        let mesh =
            matches!(bodies[i].shape, Shape::Mesh(_)) || matches!(bodies[j].shape, Shape::Mesh(_));
        let (skin, epsilon, overstep) = if mesh {
            // Stop before aligned vertices can switch to a lateral face.
            (f64::from(world.mesh_margin) + slop * 0.5, slop * 0.25, 0.)
        } else {
            (0., scale * 1e-10, scale * 4. * f64::from(f32::EPSILON))
        };
        let mut query = Query {
            a: left,
            b: right,
            skin,
            epsilon,
            overstep,
            first: f64::INFINITY,
            unresolved: false,
        };
        for (a, b) in [(i, j), (j, i)] {
            if a == j {
                query.a = right;
                query.b = left;
            }
            let Some(target) = &self.surfaces[b] else {
                continue;
            };
            let (p, q) = (query.a, query.b);
            let end = p.at(1.);
            let other = q.at(1.);
            let chord = |x| {
                [
                    q.start.local(p.start.point(x).position),
                    other.local(end.point(x).position),
                ]
            };
            let mut vertex = |x: DVec3, radius: f64| {
                let region = Region::around(
                    chord(x),
                    radius + skin + epsilon + p.deviation(q, x.length()),
                );
                target.visit(region, &mut self.remaining, |_, tri| {
                    query.test([x], tri, radius, ccd::point_face)
                })
            };
            if let Shape::Sphere { radius } = bodies[a].shape {
                vertex(DVec3::ZERO, f64::from(radius))?;
                continue;
            }
            let Some(source) = &self.surfaces[a] else {
                continue;
            };
            for &x in &source.points {
                vertex(x, 0.)?;
            }
            if a != i {
                continue;
            }
            for &(ids, _) in &source.edges {
                let x = ids.map(|k| source.points[k]);
                let [r, s] = x.map(chord);
                let reach = x[0].length().max(x[1].length());
                let region = Region::around(
                    [r[0], r[1], s[0], s[1]],
                    skin + epsilon + p.deviation(q, reach),
                );
                target.visit(region, &mut self.remaining, |face, tri| {
                    for k in 0..3 {
                        if face.ridges[k] {
                            query.test(x, [tri[k], tri[(k + 1) % 3]], 0., ccd::edge_edge);
                        }
                    }
                })?;
            }
        }
        if query.unresolved {
            return Err(RigidError::CcdBudget);
        }
        Ok(query
            .first
            .is_finite()
            .then_some(query.first * f64::from(horizon)))
    }

    pub fn rotating_floor(
        &self,
        index: usize,
        path: &Path,
        y: f32,
    ) -> Result<Option<f64>, RigidError> {
        let surface = self.surfaces[index].as_ref().expect("rotating boundary");
        let mut first = f64::INFINITY;
        for &p in &surface.points {
            let acceleration = path.acceleration(p.length(), DVec3::Y);
            let mut t = 0.;
            let mut steps = 0;
            while t < first.min(1.) {
                let point = path.at(t).point(p);
                let height = point.position.y - f64::from(y);
                let speed = -point.velocity.y;
                if height <= 1e-10 {
                    if t > 0. && speed > 0. {
                        let margin =
                            (path.start.center.y.abs() + p.length()) * 4. * f64::from(f32::EPSILON);
                        first = first.min(t + (margin / speed).min(1e-3));
                    }
                    break;
                }
                steps += 1;
                if steps > 64 {
                    return Err(RigidError::CcdBudget);
                }
                t += curve::lower_root(height, speed, acceleration);
            }
        }
        Ok(first.is_finite().then_some(first))
    }
}

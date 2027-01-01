//! Contact generation for triangle solids. The local frame of the target
//! surface is shared by all point and edge tests in a directed query.
use super::{
    Body, Boundary, Cache, Contact, DVec3, RigidError, Shape, World, boundary::Region, ccd, margin,
};

struct Manifold<'a> {
    out: &'a mut Vec<Contact>,
    start: usize,
    tolerance: f32,
}

impl Manifold<'_> {
    fn add(&mut self, mut hit: Contact) {
        if hit.a > hit.b {
            std::mem::swap(&mut hit.a, &mut hit.b);
            hit.normal = -hit.normal;
        }
        let current = &mut self.out[self.start..];
        if let Some(old) = current.iter_mut().find(|old| {
            old.normal.dot(hit.normal) > 0.999
                && old.point.distance_squared(hit.point) <= self.tolerance * self.tolerance
        }) {
            if hit.depth > old.depth {
                *old = hit;
            }
            return;
        }
        // Bound redundant support impulses on tessellated planar faces.
        if current.len() < 24 {
            self.out.push(hit);
            return;
        }
        let Some(old) = current
            .iter_mut()
            .min_by(|a, b| a.depth.total_cmp(&b.depth))
        else {
            return;
        };
        if old.depth + self.tolerance < hit.depth {
            *old = hit;
            return;
        }
        if old.depth > hit.depth + self.tolerance {
            return;
        }
        // A ring's first two dozen vertices could all be on one side.
        // Keep broadly spaced supports among the equally deep samples,
        // replacing the shallower of a redundant pair. The cap above
        // bounds this search independently of the source tessellation.
        let mut separation = current
            .iter()
            .map(|a| a.point.distance_squared(hit.point))
            .fold(f32::INFINITY, f32::min);
        let mut replace = None;
        for (i, a) in current.iter().enumerate() {
            for (j, b) in current[..i].iter().enumerate() {
                let d2 = a.point.distance_squared(b.point);
                if d2 < separation && a.depth.min(b.depth) <= hit.depth + self.tolerance {
                    separation = d2;
                    replace = Some(if a.depth < b.depth { i } else { j });
                }
            }
        }
        if let Some(index) = replace {
            current[index] = hit;
        }
    }
}

impl Cache {
    pub fn floor(&self, world: &World, i: usize, body: Body, y: f32, out: &mut Vec<Contact>) {
        let shape = self.surfaces[i]
            .as_ref()
            .expect("registered triangle boundary");
        let mut manifold = Manifold {
            start: out.len(),
            out,
            tolerance: margin(world, body) * 4.,
        };
        for &p in &shape.points {
            let point = body.position + body.rotation * p.as_vec3();
            if point.y <= y {
                manifold.add(Contact {
                    a: i,
                    b: world.bodies.len(),
                    point,
                    normal: glam::Vec3::Y,
                    depth: y - point.y,
                });
            }
        }
    }

    pub fn pair(
        &mut self,
        world: &World,
        a: usize,
        b: usize,
        bodies: &[Body],
        out: &mut Vec<Contact>,
    ) -> Result<(), RigidError> {
        let slop = margin(world, bodies[a]).max(margin(world, bodies[b]));
        let mut manifold = Manifold {
            start: out.len(),
            out,
            tolerance: slop * 4.,
        };
        for (a, b) in [(a, b), (b, a)] {
            let Some(target) = self.surfaces[b].as_ref() else {
                continue;
            };
            let (left, right) = (bodies[a], bodies[b]);
            let ra = left.rotation.as_dquat().normalize();
            let rb = right.rotation.as_dquat().normalize();
            let origin = right.position.as_dvec3();
            let offset = left.position.as_dvec3() - origin;
            let local = |p: DVec3| rb.conjugate() * (offset + ra * p);
            let mut emit = |point: DVec3, n: DVec3, depth: f64| {
                manifold.add(Contact {
                    a,
                    b,
                    normal: (rb * n).as_vec3().normalize(),
                    point: (origin + rb * point).as_vec3(),
                    depth: depth.max(0.) as f32,
                });
            };
            let skin = f64::from(world.mesh_margin);
            let mut point =
                |center: DVec3, radius: f64, budget: &mut usize| -> Result<bool, RigidError> {
                    if let Some(hit) = target.nearest(center, radius + f64::from(slop), budget)? {
                        let depth = radius - hit.distance;
                        emit(hit.position - hit.normal * (0.5 * depth), hit.normal, depth);
                        return Ok(hit.distance.abs() <= f64::from(slop));
                    }
                    Ok(false)
                };
            if let Shape::Sphere { radius } = left.shape {
                point(
                    local(DVec3::ZERO),
                    skin + f64::from(radius),
                    &mut self.remaining,
                )?;
                continue;
            }
            let Some(source) = self.surfaces[a].as_ref() else {
                continue;
            };
            let mut coincident = false;
            for &p in &source.points {
                coincident |= point(local(p), skin, &mut self.remaining)?;
            }
            // When two machined faces have identical outlines, all their
            // corners can lie on the opposing side walls after a discrete
            // step. Interior samples recover the contact plane and depth.
            if coincident {
                for face in &source.faces {
                    let [u, v, w] = face.ids.map(|i| source.points[i]);
                    point(local((u + v + w) / 3.), skin, &mut self.remaining)?;
                }
            }
            // A long edge can pass clean through a thin solid without
            // either endpoint penetrating. Split it at boundary crossings
            // and test the signed distance of each intervening interval.
            for &(ids, normal) in &source.edges {
                let segment = ids.map(|i| local(source.points[i]));
                let outward = rb.conjugate() * (ra * normal);
                let mut work = EdgeQuery {
                    segment,
                    outward,
                    skin,
                    slop: f64::from(slop),
                    cuts: &mut self.cuts,
                };
                work.contacts(target, &mut self.remaining, &mut emit)?;
            }
        }
        Ok(())
    }
}

struct EdgeQuery<'a> {
    segment: [DVec3; 2],
    outward: DVec3,
    skin: f64,
    slop: f64,
    cuts: &'a mut Vec<f64>,
}

impl EdgeQuery<'_> {
    fn contacts(
        &mut self,
        target: &Boundary,
        budget: &mut usize,
        mut emit: impl FnMut(DVec3, DVec3, f64),
    ) -> Result<(), RigidError> {
        let segment = self.segment;
        let [a, b] = segment;
        let gap = self.skin + self.slop;
        self.cuts.clear();
        target.visit(Region::around(segment, gap), budget, |face, tri| {
            let n = face.normal;
            let (p, q) = ((a - tri[0]).dot(n), (b - tri[0]).dot(n));
            if (p < 0.) != (q < 0.) {
                let t = p / (p - q);
                let crossing = a.lerp(b, t);
                if (0..3).all(|k| {
                    let edge = tri[(k + 1) % 3] - tri[k];
                    n.dot(edge.cross(crossing - tri[k])) >= -1e-12 * edge.length_squared()
                }) {
                    self.cuts.push(t);
                }
            }
            for k in 0..3 {
                if !face.ridges[k] {
                    continue;
                }
                let edge = [tri[k], tri[(k + 1) % 3]];
                let (u, v) = ccd::edge_edge(segment, edge);
                if u.x.min(u.y).min(v.x).min(v.y) <= 1e-8 {
                    continue;
                }
                let x = ccd::blend(segment, u);
                let y = ccd::blend(edge, v);
                let d = x.distance(y);
                if d > gap {
                    continue;
                }
                let Some(mut direction) = (b - a).cross(edge[1] - edge[0]).try_normalize() else {
                    continue;
                };
                let adjacent = face.edge_normals[k];
                if direction.dot(adjacent) < 0. {
                    direction = -direction;
                }
                if direction.dot(self.outward) < -1e-6 && direction.dot(adjacent) > 1e-6 {
                    emit((x + y) * 0.5, direction, self.skin - (x - y).dot(direction));
                }
            }
        })?;
        self.cuts.sort_unstable_by(f64::total_cmp);
        for pair in self.cuts.windows(2) {
            if pair[1] - pair[0] <= 1e-9 {
                continue;
            }
            let probe = a.lerp(b, 0.5 * (pair[0] + pair[1]));
            if let Some(hit) = target.nearest(probe, 0., budget)?
                && hit.distance < -self.slop
            {
                emit(
                    (probe + hit.position) * 0.5,
                    hit.normal,
                    self.skin - hit.distance,
                );
            }
        }
        Ok(())
    }
}

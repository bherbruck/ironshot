use super::{
    ContactStats, DVec3, Duration, MeshCollider, Motion, Particle, SimulationError, Vec3, World,
    bvh::{Bounds, Tree},
    ccd::{self, Hit},
};

mod trajectory;

pub(super) struct Surface {
    trajectory: trajectory::Trajectory,
    vertices: Vec<Motion>,
    tree: Tree,
    responses: Vec<Response>,
    slots: Vec<[usize; 3]>,
}

struct Response {
    ids: [usize; 3],
    inverse_mass: f64,
    incoming: DVec3,
    surface_velocity: DVec3,
    hit: Hit,
}

impl Surface {
    pub fn new(model: &MeshCollider) -> Result<Self, SimulationError> {
        let vertices: Vec<_> = model
            .positions_at(Duration::ZERO)?
            .into_iter()
            .map(|p| Motion {
                start: p.as_dvec3(),
                end: p.as_dvec3(),
            })
            .collect();
        let tree = Tree::new(&model.mesh, &vertices);
        Ok(Self {
            trajectory: Default::default(),
            vertices,
            tree,
            responses: Vec::new(),
            slots: Vec::new(),
        })
    }

    pub fn advance(
        &mut self,
        model: &MeshCollider,
        start: Duration,
        end: Duration,
    ) -> Result<(), SimulationError> {
        self.responses.clear();
        self.slots.fill([usize::MAX; 3]);
        if model.motion.is_none() && model.shapes.is_empty() && model.angular_velocity == Vec3::ZERO
        {
            return Ok(());
        }
        let from = model.sample(start);
        let to = model.sample(end);
        for (i, vertex) in self.vertices.iter_mut().enumerate() {
            vertex.start = from.position(i)?.as_dvec3();
            vertex.end = to.position(i)?.as_dvec3();
        }
        self.trajectory.update(model, &from, &to, &self.vertices);
        self.tree.refit(&self.vertices);
        Ok(())
    }

    pub fn recover(&self, p: Vec3, radius: f32) -> Option<Vec3> {
        self.tree
            .recover(p.as_dvec3(), &self.vertices, radius.into())
            .map(|v| v.as_vec3())
    }

    pub fn pass<'a>(
        &'a mut self,
        model: &MeshCollider,
        world: &World,
        stats: &'a mut ContactStats,
        hz: f64,
    ) -> Pass<'a> {
        Pass {
            surface: self,
            radius: f64::from(model.thickness),
            hz,
            stats,
            limit: world.mesh_contact_limit,
            feature: 0,
        }
    }

    // Keep up to three distinct contact normals per moving cloth feature.
    // A fast glancing hit can slide past a finite face before the last
    // constraint sweep. Its velocity response must still be applied.
    fn remember(&mut self, feature: usize, response: Response) {
        if feature >= self.slots.len() {
            self.slots.resize(feature + 1, [usize::MAX; 3]);
        }
        for id in &mut self.slots[feature] {
            if *id == usize::MAX {
                *id = self.responses.len();
                self.responses.push(response);
                return;
            }
            if self.responses[*id].hit.normal.dot(response.hit.normal) > 0.999 {
                self.responses[*id] = response;
                return;
            }
        }
    }

    pub fn respond(
        &self,
        model: &MeshCollider,
        particles: &mut [Particle],
    ) -> Result<(), SimulationError> {
        for response in &self.responses {
            let Response {
                ids,
                inverse_mass,
                incoming,
                surface_velocity,
                hit,
            } = *response;
            let position = ccd::blend(ids.map(|i| particles[i].position.as_dvec3()), hit.weights);
            let n = hit.normal;
            if (position - hit.surface).dot(n) > f64::from(model.thickness) + hit.tolerance * 2. {
                continue;
            }
            let velocity = ccd::blend(ids.map(|i| particles[i].velocity.as_dvec3()), hit.weights)
                - surface_velocity;
            let normal = velocity.dot(n);
            let before = incoming.dot(n);
            let rebound = (-before * f64::from(model.restitution)).max(0.);
            // Clamp artificial exit velocity from overlap repair. Evaluate
            // friction relative to the moving material, not the world.
            let outgoing = normal.min(before).max(rebound);
            let tangent = velocity - n * normal;
            let friction = (rebound - before).max(0.) * f64::from(model.friction);
            let impulse =
                (n * (outgoing - normal) - tangent.clamp_length_max(friction)) / inverse_mass;
            for (k, i) in ids.into_iter().enumerate() {
                let p = &mut particles[i];
                let share = hit.weights[k] * f64::from(p.inverse_mass);
                if share > 0. {
                    p.velocity = (p.velocity.as_dvec3() + impulse * share).as_vec3();
                    if !p.velocity.is_finite() {
                        return Err(SimulationError::Diverged);
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) struct Pass<'a> {
    surface: &'a mut Surface,
    radius: f64,
    hz: f64,
    stats: &'a mut ContactStats,
    limit: usize,
    feature: usize,
}

impl Pass<'_> {
    /// The feature's arity selects vertex-face, edge-edge or face-vertex.
    /// Lower-dimensional contact owns boundaries to avoid double impulses.
    pub fn project<const N: usize>(
        &mut self,
        ids: [usize; N],
        particles: &mut [Particle],
        previous: &[Vec3],
    ) -> Result<(), SimulationError> {
        let feature = self.feature;
        self.feature += 1;
        if ids.iter().all(|&i| particles[i].inverse_mass == 0.) {
            return Ok(());
        }
        let motion = ids.map(|i| Motion {
            start: previous[i].as_dvec3(),
            end: particles[i].position.as_dvec3(),
        });
        let swept = Bounds::swept(motion);
        let epsilon = swept.tolerance();
        let radius = self.radius;
        let curve = &self.surface.trajectory;
        let vertices = &self.surface.vertices;
        let query = swept.pad(radius + epsilon + curve.deviation());
        let mut best = None;
        let mut consider = |candidate: Option<Hit>| -> Result<(), SimulationError> {
            if self.stats.candidates == self.limit {
                return Err(SimulationError::ContactBudget);
            }
            self.stats.candidates += 1;
            if let Some(hit) = candidate {
                if N > 1 && (0..N).any(|i| hit.weights[i] <= 1e-8) {
                    return Ok(());
                }
                // A resting contact with zero depth should not mask a
                // different face crossed during this same sweep.
                let replace = best.is_none_or(|old: Hit| {
                    if (hit.depth > epsilon) != (old.depth > epsilon) {
                        hit.depth > epsilon
                    } else {
                        hit.time < old.time || (hit.time == old.time && hit.depth > old.depth)
                    }
                });
                if replace {
                    best = Some(hit);
                }
            }
            Ok(())
        };
        self.surface.tree.visit(query, |face| {
            let v = face.ids.map(|i| self.surface.vertices[i]);
            match N {
                1 => consider(curve.sweep(
                    [motion[0]],
                    face.ids,
                    vertices,
                    radius,
                    epsilon,
                    ccd::point_face,
                )?)?,
                2 => {
                    for j in 0..3 {
                        let edge = [v[j], v[(j + 1) % 3]];
                        if !face.edges[j] || !query.overlaps(Bounds::swept(edge)) {
                            continue;
                        }
                        consider(curve.sweep(
                            [motion[0], motion[1]],
                            [face.ids[j], face.ids[(j + 1) % 3]],
                            vertices,
                            radius,
                            epsilon,
                            ccd::edge_edge,
                        )?)?;
                    }
                }
                3 => {
                    for ((point, owned), id) in v.into_iter().zip(face.vertices).zip(face.ids) {
                        if !owned || !query.overlaps(Bounds::swept([point])) {
                            continue;
                        }
                        consider(curve.sweep(
                            [motion[0], motion[1], motion[2]],
                            [id],
                            vertices,
                            radius,
                            epsilon,
                            ccd::face_point,
                        )?)?;
                    }
                }
                _ => unreachable!(),
            }
            Ok(())
        })?;
        let Some(hit) = best else {
            return Ok(());
        };
        let mut inverse_mass = 0.;
        let mut incoming = DVec3::ZERO;
        for (k, i) in ids.into_iter().enumerate() {
            let w = hit.weights[k];
            inverse_mass += w * w * f64::from(particles[i].inverse_mass);
            incoming += particles[i].velocity.as_dvec3() * w;
        }
        if inverse_mass <= 0. {
            return Ok(());
        }
        for (k, i) in ids.into_iter().enumerate() {
            let p = &mut particles[i];
            let weight = hit.weights[k] * f64::from(p.inverse_mass) / inverse_mass;
            if weight > 0. {
                p.position = (p.position.as_dvec3() + hit.normal * (hit.depth * weight)).as_vec3();
            }
        }
        match N {
            1 => self.stats.vertex_face += 1,
            2 => self.stats.edge_edge += 1,
            _ => self.stats.face_vertex += 1,
        }
        let mut indices = [ids[0]; 3];
        indices[..N].copy_from_slice(&ids);
        let surface_velocity = hit.travel * self.hz;
        self.surface.remember(
            feature,
            Response {
                ids: indices,
                inverse_mass,
                incoming: incoming - surface_velocity,
                surface_velocity,
                hit,
            },
        );
        Ok(())
    }
}

//! Vertex-face and edge-edge collisions against prescribed meshes.
//! All geometric predicates operate in double precision.
use super::{Duration, Mesh, Particle, SimulationError, Vec3, World};
use crate::{Transform, animation::Channel};
use glam::{DVec3, Mat4, Vec4};
use std::{collections::BTreeSet, sync::Arc};

mod bvh;
pub(crate) mod ccd;
mod surface;
use ccd::Motion;
use surface::Surface;

#[derive(Clone, Debug)]
struct Shape {
    time: Duration,
    vertices: Arc<[Vec3]>,
}

/// Triangle obstacles for particles and both sides of cloth. Motion is
/// prescribed, with no impulse transferred back to the obstacle.
///
/// The local mesh is deformed first, then transformed by `transform` and
/// finally by the sampled animation channel. Set [Self::solid] only on a
/// closed mesh with outward winding in world space.
#[derive(Clone, Debug)]
pub struct MeshCollider {
    mesh: Arc<Mesh>,
    shapes: Vec<Shape>,
    pub transform: Mat4,
    pub motion: Option<Channel<Transform>>,
    /// Surface clearance in metres. Zero gives point contacts.
    pub thickness: f32,
    pub restitution: f32,
    pub friction: f32,
    /// Recover particles initially inside a closed, outward-wound solid.
    /// Open and two-sided surfaces should leave this disabled.
    pub solid: bool,
}

impl MeshCollider {
    pub fn new(mesh: impl Into<Arc<Mesh>>) -> Self {
        Self {
            mesh: mesh.into(),
            shapes: Vec::new(),
            transform: Mat4::IDENTITY,
            motion: None,
            thickness: 0.001,
            restitution: 0.,
            friction: 0.5,
            solid: false,
        }
    }

    /// Insert or replace a local-space vertex key. Vertex order and topology
    /// must match the source mesh. Deformations interpolate linearly from
    /// the base mesh at zero and hold the last shape after its key.
    pub fn set_vertices(
        &mut self,
        time: Duration,
        vertices: impl Into<Arc<[Vec3]>>,
    ) -> Result<(), SimulationError> {
        let vertices = vertices.into();
        if vertices.len() != self.mesh.positions().len() || vertices.iter().any(|p| !p.is_finite())
        {
            return Err(SimulationError::Collider);
        }
        let shape = Shape { time, vertices };
        match self.shapes.binary_search_by_key(&time, |key| key.time) {
            Ok(i) => self.shapes[i] = shape,
            Err(i) => self.shapes.insert(i, shape),
        }
        Ok(())
    }

    pub(super) fn validate(&self) -> Result<(), SimulationError> {
        let m = self.transform;
        if !self.thickness.is_finite()
            || self.thickness < 0.
            || !self.friction.is_finite()
            || self.friction < 0.
            || !(0.0..=1.).contains(&self.restitution)
            || !m.is_finite()
            || m.row(3) != Vec4::W
            || !m.inverse().is_finite()
            || !self.mesh.indices().iter().any(|tri| {
                let [a, b, c] = tri.map(|i| self.mesh.positions()[i as usize].as_dvec3());
                (b - a).cross(c - a).length_squared() > 0.
            })
        {
            return Err(SimulationError::Collider);
        }
        Ok(())
    }

    /// Evaluate the exact world-space vertices at a key or a tick boundary.
    pub fn positions_at(&self, time: Duration) -> Result<Vec<Vec3>, SimulationError> {
        let frame = self.sample(time);
        (0..self.mesh.positions().len())
            .map(|i| frame.position(i))
            .collect()
    }

    fn sample(&self, time: Duration) -> Sample<'_> {
        let index = self.shapes.partition_point(|key| key.time <= time);
        let (from, start) = if index == 0 {
            (self.mesh.positions(), Duration::ZERO)
        } else {
            let key = &self.shapes[index - 1];
            (key.vertices.as_ref(), key.time)
        };
        let (to, fraction) = if let Some(next) = self.shapes.get(index) {
            (
                next.vertices.as_ref(),
                ((time - start).as_secs_f64() / (next.time - start).as_secs_f64()) as f32,
            )
        } else {
            (from, 0.)
        };
        let matrix = self
            .motion
            .as_ref()
            .map_or(self.transform, |m| m.sample(time).matrix() * self.transform);
        Sample {
            from,
            to,
            fraction,
            matrix,
        }
    }
}

struct Sample<'a> {
    from: &'a [Vec3],
    to: &'a [Vec3],
    fraction: f32,
    matrix: Mat4,
}

impl Sample<'_> {
    fn position(&self, i: usize) -> Result<Vec3, SimulationError> {
        let p = self
            .matrix
            .transform_point3(self.from[i].lerp(self.to[i], self.fraction));
        if p.is_finite() {
            Ok(p)
        } else {
            Err(SimulationError::Collider)
        }
    }
}

/// Counts across all constraint sweeps of one fixed tick.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContactStats {
    pub candidates: usize,
    pub vertex_face: usize,
    pub edge_edge: usize,
    pub face_vertex: usize,
    pub recovered: usize,
}

pub(super) struct Workspace {
    pub stats: ContactStats,
    surfaces: Vec<Surface>,
    edges: Vec<[usize; 2]>,
}

fn tick_time(tick: u64, hz: u16) -> Duration {
    let hz = u64::from(hz);
    Duration::new(
        tick / hz,
        (((tick % hz) * 1_000_000_000 + hz / 2) / hz) as u32,
    )
}

impl Workspace {
    pub fn new(world: &World) -> Result<Self, SimulationError> {
        let surfaces = world
            .meshes
            .iter()
            .map(Surface::new)
            .collect::<Result<_, _>>()?;
        let mut edges = BTreeSet::new();
        if !world.meshes.is_empty() {
            for tri in &world.triangles {
                let [a, b, c] = tri.map(|i| i as usize);
                for [x, y] in [[a, b], [b, c], [c, a]] {
                    edges.insert([x.min(y), x.max(y)]);
                }
            }
        }
        Ok(Self {
            stats: ContactStats::default(),
            surfaces,
            edges: edges.into_iter().collect(),
        })
    }

    pub fn prepare(
        &mut self,
        world: &World,
        tick: u64,
        particles: &mut [Particle],
    ) -> Result<(), SimulationError> {
        self.stats = ContactStats::default();
        if self.surfaces.is_empty() {
            return Ok(());
        }
        let start = tick_time(tick, world.ticks_per_second);
        let end = tick_time(
            tick.checked_add(1).ok_or(SimulationError::Time)?,
            world.ticks_per_second,
        );
        for (surface, model) in self.surfaces.iter_mut().zip(&world.meshes) {
            surface.advance(model, start, end)?;
            if tick == 0 && model.solid {
                for point in particles.iter_mut().filter(|p| p.inverse_mass > 0.) {
                    if let Some(position) = surface.recover(point.position, model.thickness) {
                        point.position = position;
                        self.stats.recovered += 1;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn project(
        &mut self,
        world: &World,
        particles: &mut [Particle],
        previous: &[Vec3],
    ) -> Result<(), SimulationError> {
        for (surface, model) in self.surfaces.iter_mut().zip(&world.meshes) {
            let mut pass = surface.pass(model, world, &mut self.stats);
            for i in 0..particles.len() {
                if particles[i].inverse_mass > 0. {
                    pass.project([i], particles, previous)?;
                }
            }
            for &ids in &self.edges {
                pass.project(ids, particles, previous)?;
            }
            for tri in &world.triangles {
                pass.project(tri.map(|i| i as usize), particles, previous)?;
            }
        }
        Ok(())
    }

    pub fn respond(
        &self,
        world: &World,
        particles: &mut [Particle],
    ) -> Result<(), SimulationError> {
        for (surface, model) in self.surfaces.iter().zip(&world.meshes) {
            surface.respond(model, particles)?;
        }
        Ok(())
    }
}

//! Deterministic particles and cloth using extended position-based dynamics (XPBD).
//!
//! Build a [World] once. Its [Solver] caches whole simulation ticks, so forward
//! playback is incremental and seeking backward replays the same initial state.
//! Positions are in metres, time in seconds and masses in kilograms.
//!
//! ```
//! use ironshot::{Instance, Material, Scene, simulation::{ClothGrid, Plane, World}};
//! use std::time::Duration;
//!
//! let mut world = World::cloth(ClothGrid { cols: 10, rows: 6, ..Default::default() })?;
//! world.pin(0)?;
//! world.pin(10)?;
//! world.add_plane(Plane::default())?;
//! let mut solver = world.solver()?;
//! let mut scene = Scene::default();
//! solver.seek(Duration::from_millis(250))?;
//! let id = scene.push(Instance::new(solver.mesh()?, Material::default()));
//! solver.seek(Duration::from_millis(500))?;
//! scene.instances[0].mesh = solver.mesh()?.into();
//! assert_eq!(scene.instances[0].id, id);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::time::Duration;

use glam::{Quat, Vec2, Vec3};
use thiserror::Error;

use crate::{Mesh, MeshError};

mod contact;
pub(crate) use contact::ccd;
pub use contact::{ContactStats, MeshCollider};

#[derive(Debug, Error)]
pub enum SimulationError {
    #[error("invalid particle position, velocity or inverse mass")]
    Particle,
    #[error("unknown particle index {0}")]
    Index(usize),
    #[error("a spring needs distinct endpoints, positive length and nonnegative compliance")]
    Spring,
    #[error("invalid plane normal, offset, restitution or friction")]
    Plane,
    #[error("invalid mesh collider, vertex key, clearance or response coefficients")]
    Collider,
    #[error("mesh contact work limit exceeded during one simulation tick")]
    ContactBudget,
    #[error("invalid cloth dimensions, pose or material")]
    Grid,
    #[error("invalid gravity, damping, tick rate or solver iteration count")]
    Settings,
    #[error("requested time exceeds the simulation clock")]
    Time,
    #[error("simulated position or velocity is no longer finite")]
    Diverged,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    pub position: Vec3,
    pub velocity: Vec3,
    /// Zero pins this particle to its initial position.
    pub inverse_mass: f32,
}

impl Default for Particle {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            velocity: Vec3::ZERO,
            inverse_mass: 1.0,
        }
    }
}

/// The allowed half-space satisfies `normal.dot(position) >= offset`.
/// The normal is normalized at insertion. Particles are treated as points.
#[derive(Clone, Copy, Debug)]
pub struct Plane {
    pub normal: Vec3,
    pub offset: f32,
    pub restitution: f32,
    pub friction: f32,
}

impl Default for Plane {
    fn default() -> Self {
        Self {
            normal: Vec3::Y,
            offset: 0.0,
            restitution: 0.0,
            friction: 0.5,
        }
    }
}

/// A centered XZ sheet. Columns and rows count quads. Vertices are in row-major
/// order, starting at local (-width/2, 0, -depth/2). The front faces local +Y.
#[derive(Clone, Copy, Debug)]
pub struct ClothGrid {
    pub cols: u32,
    pub rows: u32,
    pub width: f32,
    pub depth: f32,
    pub center: Vec3,
    pub rotation: Quat,
    /// Mass per square metre.
    pub density: f32,
    /// Inverse spring stiffness in metres per newton. Zero means rigid.
    pub stretch_compliance: f32,
    pub shear_compliance: f32,
    /// Second-neighbor distance springs approximate bending resistance.
    pub bend_compliance: f32,
}

impl Default for ClothGrid {
    fn default() -> Self {
        Self {
            cols: 16,
            rows: 16,
            width: 1.0,
            depth: 1.0,
            center: Vec3::Y,
            rotation: Quat::IDENTITY,
            density: 0.25,
            stretch_compliance: 1e-5,
            shear_compliance: 2e-4,
            bend_compliance: 0.05,
        }
    }
}

#[derive(Clone, Debug)]
struct Spring {
    a: usize,
    b: usize,
    rest: f32,
    compliance: f32,
}

#[derive(Clone, Debug)]
pub struct World {
    pub gravity: Vec3,
    /// Exponential velocity damping rate per second.
    pub damping: f32,
    pub ticks_per_second: u16,
    pub iterations: u8,
    particles: Vec<Particle>,
    springs: Vec<Spring>,
    planes: Vec<Plane>,
    meshes: Vec<MeshCollider>,
    /// Maximum candidate feature pairs tested per tick, across all sweeps.
    pub mesh_contact_limit: usize,
    triangles: Vec<[u32; 3]>,
    uvs: Vec<Vec2>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            gravity: Vec3::NEG_Y * 9.81,
            damping: 0.35,
            ticks_per_second: 240,
            iterations: 5,
            particles: Vec::new(),
            springs: Vec::new(),
            planes: Vec::new(),
            meshes: Vec::new(),
            mesh_contact_limit: 2_000_000,
            triangles: Vec::new(),
            uvs: Vec::new(),
        }
    }
}

impl World {
    pub fn add_particle(&mut self, mut particle: Particle) -> Result<usize, SimulationError> {
        if !particle.position.is_finite()
            || !particle.velocity.is_finite()
            || !particle.inverse_mass.is_finite()
            || particle.inverse_mass < 0.0
        {
            return Err(SimulationError::Particle);
        }
        if particle.inverse_mass == 0.0 {
            particle.velocity = Vec3::ZERO;
        }
        let index = self.particles.len();
        self.particles.push(particle);
        Ok(index)
    }

    pub fn pin(&mut self, index: usize) -> Result<(), SimulationError> {
        let p = self
            .particles
            .get_mut(index)
            .ok_or(SimulationError::Index(index))?;
        p.inverse_mass = 0.0;
        p.velocity = Vec3::ZERO;
        Ok(())
    }

    /// Connect two particles using their initial separation as the rest length.
    pub fn add_spring(
        &mut self,
        a: usize,
        b: usize,
        compliance: f32,
    ) -> Result<(), SimulationError> {
        let at = |i: usize| self.particles.get(i).ok_or(SimulationError::Index(i));
        let rest = at(a)?.position.distance(at(b)?.position);
        if rest <= 0.0 || !rest.is_finite() || compliance < 0.0 || !compliance.is_finite() {
            return Err(SimulationError::Spring);
        }
        self.springs.push(Spring {
            a,
            b,
            rest,
            compliance,
        });
        Ok(())
    }

    pub fn add_plane(&mut self, mut plane: Plane) -> Result<(), SimulationError> {
        plane.normal = plane.normal.try_normalize().ok_or(SimulationError::Plane)?;
        if !plane.offset.is_finite()
            || !(0.0..=1.0).contains(&plane.restitution)
            || !plane.friction.is_finite()
            || plane.friction < 0.0
        {
            return Err(SimulationError::Plane);
        }
        self.planes.push(plane);
        Ok(())
    }

    /// Add a static or animated kinematic triangle surface. The same mesh
    /// can be shared by the simulator and a scene instance.
    pub fn add_mesh(&mut self, collider: MeshCollider) -> Result<(), SimulationError> {
        collider.validate()?;
        self.meshes.push(collider);
        Ok(())
    }

    /// Build stretch, shear and bend constraints. As in Bloodshot's grid,
    /// alternating diagonals give each quad one shear spring along its hinge.
    pub fn cloth(grid: ClothGrid) -> Result<Self, SimulationError> {
        let count = (u64::from(grid.cols) + 1).checked_mul(u64::from(grid.rows) + 1);
        if grid.cols == 0
            || grid.rows == 0
            || count.is_none_or(|n| n > u64::from(u32::MAX))
            || u64::from(grid.cols) * u64::from(grid.rows) > u64::from(u32::MAX) / 2
            || !grid.center.is_finite()
            || !grid.rotation.is_normalized()
            || [
                grid.stretch_compliance,
                grid.shear_compliance,
                grid.bend_compliance,
            ]
            .iter()
            .any(|&n| !n.is_finite() || n < 0.0)
            || [grid.width, grid.depth, grid.density]
                .iter()
                .any(|&n| !n.is_finite() || n <= 0.0)
        {
            return Err(SimulationError::Grid);
        }
        let mut world = Self::default();
        let stride = grid.cols as usize + 1;
        let size = Vec2::new(grid.width, grid.depth);
        let resolution = Vec2::new(grid.cols as f32, grid.rows as f32);
        let cell = size / resolution;
        let mass = grid.density * cell.x * cell.y;
        if !mass.is_finite() || mass <= 0.0 {
            return Err(SimulationError::Grid);
        }
        for row in 0..=grid.rows {
            for col in 0..=grid.cols {
                let uv = Vec2::new(col as f32, row as f32) / resolution;
                let p = (uv - Vec2::splat(0.5)) * size;
                let x_weight = if col == 0 || col == grid.cols {
                    0.5
                } else {
                    1.0
                };
                let z_weight = if row == 0 || row == grid.rows {
                    0.5
                } else {
                    1.0
                };
                let i = world.add_particle(Particle {
                    position: grid.center + grid.rotation * Vec3::new(p.x, 0.0, p.y),
                    inverse_mass: (mass * x_weight * z_weight).recip(),
                    ..Particle::default()
                })?;
                world.uvs.push(uv);
                for (n, step) in [(col, 1), (row, stride)] {
                    if n > 0 {
                        world.add_spring(i - step, i, grid.stretch_compliance)?;
                    }
                    if n > 1 {
                        world.add_spring(i - 2 * step, i, grid.bend_compliance)?;
                    }
                }
                if row > 0 && col > 0 {
                    let [a, b, c, d] = [i - stride - 1, i - stride, i - 1, i].map(|v| v as u32);
                    let (hinge, faces) = if (row + col).is_multiple_of(2) {
                        ((a, d), [[a, c, d], [a, d, b]])
                    } else {
                        ((b, c), [[a, c, b], [b, c, d]])
                    };
                    world.add_spring(
                        hinge.0 as usize,
                        hinge.1 as usize,
                        0.5 * grid.shear_compliance,
                    )?;
                    world.triangles.extend(faces);
                }
            }
        }
        Ok(world)
    }

    /// Create an independent timeline with reusable scratch storage.
    pub fn solver(&self) -> Result<Solver<'_>, SimulationError> {
        if self.ticks_per_second == 0
            || self.mesh_contact_limit == 0
            || self.iterations == 0
            || !self.gravity.is_finite()
            || self.damping < 0.0
            || !self.damping.is_finite()
        {
            return Err(SimulationError::Settings);
        }
        Ok(Solver {
            world: self,
            tick: 0,
            state: self.particles.clone(),
            display: self.particles.clone(),
            previous: vec![Vec3::ZERO; self.particles.len()],
            multipliers: vec![0.0; self.springs.len()],
            contacts: contact::Workspace::new(self)?,
        })
    }
}

/// Cached simulation for one playhead. The world is immutable while a solver borrows it.
pub struct Solver<'a> {
    world: &'a World,
    tick: u64,
    state: Vec<Particle>,
    display: Vec<Particle>,
    previous: Vec<Vec3>,
    multipliers: Vec<f32>,
    contacts: contact::Workspace,
}

impl Solver<'_> {
    /// Mesh contact work performed for the most recently evaluated tick.
    pub fn contact_stats(&self) -> ContactStats {
        self.contacts.stats
    }

    pub fn particles(&self) -> &[Particle] {
        &self.display
    }

    /// Seek to absolute time. With moving meshes a fractional tick solves
    /// only through the requested instant, so a late sweep cannot launch
    /// particles early. Other scenes interpolate the adjacent tick states.
    pub fn seek(&mut self, time: Duration) -> Result<(), SimulationError> {
        const NANOS: u128 = 1_000_000_000;
        let ticks = time.as_nanos() * u128::from(self.world.ticks_per_second);
        let whole = u64::try_from(ticks / NANOS).map_err(|_| SimulationError::Time)?;
        if whole < self.tick {
            self.state.copy_from_slice(&self.world.particles);
            self.tick = 0;
            self.contacts.stats = ContactStats::default();
        }
        while self.tick < whole {
            if let Err(err) = step(
                self.world,
                &mut self.state,
                &mut self.previous,
                &mut self.multipliers,
                &mut self.contacts,
                self.tick,
                None,
            ) {
                self.state.copy_from_slice(&self.world.particles);
                self.tick = 0;
                return Err(err);
            }
            self.tick += 1;
        }
        self.display.copy_from_slice(&self.state);
        let fraction = (ticks % NANOS) as f32 / NANOS as f32;
        if fraction > 0.0 {
            let moving = self.world.meshes.iter().any(MeshCollider::animated);
            if let Err(error) = step(
                self.world,
                &mut self.display,
                &mut self.previous,
                &mut self.multipliers,
                &mut self.contacts,
                self.tick,
                moving.then_some(time),
            ) {
                self.display.copy_from_slice(&self.state);
                return Err(error);
            }
            if moving {
                return Ok(());
            }
            for (p, previous) in self.display.iter_mut().zip(&self.state) {
                p.position = previous.position.lerp(p.position, fraction);
                p.velocity = previous.velocity.lerp(p.velocity, fraction);
            }
        }
        Ok(())
    }

    /// Export only the cloth vertices as a renderable surface. Each pair of
    /// triangles retains its quad label for picking, along with the original UVs.
    /// A world containing only free particles returns [MeshError::Empty].
    pub fn mesh(&self) -> Result<Mesh, MeshError> {
        let count = self.world.uvs.len();
        let positions: Vec<_> = self.display[..count].iter().map(|p| p.position).collect();
        let mut normals = vec![Vec3::ZERO; count];
        for tri in &self.world.triangles {
            let [a, b, c] = tri.map(|i| i as usize);
            let normal = (positions[b] - positions[a]).cross(positions[c] - positions[a]);
            for i in [a, b, c] {
                normals[i] += normal;
            }
        }
        for n in &mut normals {
            *n = n.normalize_or(Vec3::Y);
        }
        let faces = (0..self.world.triangles.len())
            .map(|i| (i / 2) as u32)
            .collect();
        Mesh::new(positions, self.world.triangles.clone())?
            .with_normals(normals)?
            .with_uvs(self.world.uvs.clone())?
            .with_faces(faces)
    }
}

// Small-step XPBD. Velocity prediction, positional corrections and contact
// response run in stable insertion order. Contact buffers retain capacity.
fn step(
    world: &World,
    particles: &mut [Particle],
    previous: &mut [Vec3],
    multipliers: &mut [f32],
    contacts: &mut contact::Workspace,
    tick: u64,
    stop: Option<Duration>,
) -> Result<(), SimulationError> {
    let slices = contacts.schedule(world, tick, stop)?;
    for slice in 0..slices {
        let hz = contacts.prepare(world, slice, particles)?;
        integrate(world, particles, previous, multipliers, contacts, hz)?;
    }
    Ok(())
}

fn integrate(
    world: &World,
    particles: &mut [Particle],
    previous: &mut [Vec3],
    multipliers: &mut [f32],
    contacts: &mut contact::Workspace,
    hz: f32,
) -> Result<(), SimulationError> {
    let dt = hz.recip();
    let decay = (-world.damping * dt).exp();
    for (p, last) in particles.iter_mut().zip(previous.iter_mut()) {
        *last = p.position;
        if p.inverse_mass != 0.0 {
            p.velocity = (p.velocity + world.gravity * dt) * decay;
            p.position += p.velocity * dt;
        }
    }

    multipliers.fill(0.0);
    for _ in 0..world.iterations {
        for (spring, lambda) in world.springs.iter().zip(multipliers.iter_mut()) {
            let Spring {
                a,
                b,
                rest,
                compliance,
            } = *spring;
            let wa = particles[a].inverse_mass;
            let wb = particles[b].inverse_mass;
            if wa + wb == 0.0 {
                continue;
            }
            let delta = particles[b].position - particles[a].position;
            let length = delta.length();
            let direction = if length > 0.0 {
                delta / length
            } else {
                // Coincident endpoints can still separate along the rest axis.
                (world.particles[b].position - world.particles[a].position) / rest
            };
            let alpha = compliance * hz * hz;
            let change = (rest - length - alpha * *lambda) / (wa + wb + alpha);
            *lambda += change;
            particles[a].position -= direction * (wa * change);
            particles[b].position += direction * (wb * change);
        }
        for plane in &world.planes {
            for p in particles.iter_mut().filter(|p| p.inverse_mass != 0.0) {
                let depth = plane.offset - plane.normal.dot(p.position);
                if depth > 0.0 {
                    p.position += plane.normal * depth;
                }
            }
        }
        contacts.project(world, particles, previous)?;
    }

    for (p, &last) in particles.iter_mut().zip(previous.iter()) {
        if p.inverse_mass == 0.0 {
            continue;
        }
        let incoming = p.velocity;
        p.velocity = (p.position - last) * hz;
        for plane in &world.planes {
            let n = plane.normal;
            let gap = n.dot(p.position) - plane.offset;
            if gap > 1e-6 {
                continue;
            }
            let vn = p.velocity.dot(n);
            let rebound = (-incoming.dot(n) * plane.restitution).max(0.0);
            let tangent = p.velocity - n * vn;
            let friction = (rebound - incoming.dot(n)).max(0.0) * plane.friction;
            // Correcting pre-existing penetration must not launch a particle.
            let outgoing = vn.min(incoming.dot(n)).max(rebound);
            p.velocity = n * outgoing + tangent - tangent.clamp_length_max(friction);
        }
        if !p.position.is_finite() || !p.velocity.is_finite() {
            return Err(SimulationError::Diverged);
        }
    }
    contacts.respond(world, particles)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_tick_seeking_is_independent_of_playback_order() {
        let mut world = World::cloth(ClothGrid {
            cols: 5,
            rows: 4,
            ..Default::default()
        })
        .unwrap();
        world.pin(0).unwrap();
        world.pin(5).unwrap();
        world.add_plane(Plane::default()).unwrap();
        let mut solver = world.solver().unwrap();
        let time = Duration::from_millis(317);
        solver.seek(time).unwrap();
        let expected = solver.particles().to_vec();
        assert!(expected[29].position.y < 1.0);
        solver.seek(Duration::from_secs(1)).unwrap();
        assert!(solver.particles().iter().all(|p| p.position.y >= 0.0));
        solver.seek(Duration::from_millis(13)).unwrap();
        solver.seek(time).unwrap();
        assert_eq!(solver.particles(), expected);
        assert_eq!(solver.particles()[0], world.particles[0]);
        assert_eq!(solver.particles()[5], world.particles[5]);
        solver.seek(Duration::ZERO).unwrap();
        assert_eq!(solver.particles(), world.particles);
    }

    #[test]
    fn surface_retains_uvs_labels_normals_and_mass() {
        let mut world = World::cloth(ClothGrid {
            cols: 4,
            rows: 2,
            width: 4.0,
            depth: 2.0,
            density: 0.5,
            ..Default::default()
        })
        .unwrap();
        let mass: f32 = world.particles.iter().map(|p| p.inverse_mass.recip()).sum();
        assert!((mass - 4.0).abs() < 1e-6);
        world.add_particle(Particle::default()).unwrap();
        let mesh = world.solver().unwrap().mesh().unwrap();
        assert_eq!(mesh.positions().len(), 15);
        assert_eq!(mesh.indices().len(), 16);
        assert_eq!(mesh.face(10), 5);
        assert_eq!(mesh.face(11), 5);
        assert_eq!(mesh.uvs().unwrap()[14], Vec2::ONE);
        assert!(mesh.normals().unwrap().iter().all(|&n| n == Vec3::Y));
    }

    #[test]
    fn compliant_spring_extends_but_rigid_link_holds() {
        let length = |compliance| {
            let mut world = World::default();
            let a = world
                .add_particle(Particle {
                    position: Vec3::Y,
                    ..Particle::default()
                })
                .unwrap();
            let b = world.add_particle(Particle::default()).unwrap();
            world.pin(a).unwrap();
            world.add_spring(a, b, compliance).unwrap();
            let mut solver = world.solver().unwrap();
            solver.seek(Duration::from_millis(100)).unwrap();
            let p = solver.particles();
            p[a].position.distance(p[b].position)
        };
        assert!((length(0.0) - 1.0).abs() < 1e-5);
        assert!(length(0.01) > 1.02);
    }

    #[test]
    fn plane_rebounds_dissipate_and_friction_reduces_slide() {
        let mut world = World {
            ticks_per_second: 100,
            gravity: Vec3::ZERO,
            damping: 0.0,
            ..World::default()
        };
        world
            .add_particle(Particle {
                position: Vec3::Y * 0.01,
                velocity: Vec3::new(3.0, -2.0, 0.0),
                ..Particle::default()
            })
            .unwrap();
        world
            .add_plane(Plane {
                restitution: 0.5,
                friction: 0.25,
                ..Default::default()
            })
            .unwrap();
        let mut solver = world.solver().unwrap();
        solver.seek(Duration::from_millis(10)).unwrap();
        let p = solver.particles()[0];
        assert_eq!(p.position.y, 0.0);
        assert!(p.velocity.abs_diff_eq(Vec3::new(2.25, 1.0, 0.0), 1e-5));
        solver.seek(Duration::from_millis(20)).unwrap();
        assert!(solver.particles()[0].position.y > 0.0);
    }

    #[test]
    fn dropped_cloth_settles_on_floor() {
        let mut world = World::cloth(ClothGrid {
            cols: 4,
            rows: 4,
            ..Default::default()
        })
        .unwrap();
        world.add_plane(Plane::default()).unwrap();
        let mut solver = world.solver().unwrap();
        solver.seek(Duration::from_secs(1)).unwrap();
        for p in solver.particles() {
            assert_eq!(p.position.y, 0.0);
            assert!(p.velocity.length() < 1e-5);
        }
    }

    #[test]
    fn rejects_bad_topology_and_invalid_solver_settings() {
        let mut world = World::default();
        world.add_particle(Particle::default()).unwrap();
        assert!(world.add_spring(0, 0, 0.0).is_err());
        assert!(world.add_spring(0, 1, 0.0).is_err());
        assert!(world.pin(3).is_err());
        assert!(
            world
                .add_plane(Plane {
                    normal: Vec3::ZERO,
                    ..Plane::default()
                })
                .is_err()
        );
        assert!(matches!(
            world.solver().unwrap().mesh(),
            Err(MeshError::Empty)
        ));
        world.ticks_per_second = 0;
        assert!(world.solver().is_err());
        assert!(
            World::cloth(ClothGrid {
                cols: 0,
                ..ClothGrid::default()
            })
            .is_err()
        );
    }
}

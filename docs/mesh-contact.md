# Cloth and particle contact with CAD meshes

Use an indexed `Mesh` as a kinematic obstacle in `simulation::World`. The obstacle can stay still, follow a transform channel, deform from vertex keys or combine both kinds of motion. It transfers motion to the cloth or particles and follows its prescribed path regardless of the reaction force.

## Try the forming die

```sh
cargo run --release --example drape -- drape.gif
cargo run --release --example drape -- drape.png 24
```

The CPU example drops a gridded swatch onto a rising, machined die. The die's render instance and collider share an `Arc<Mesh>` and follow the same transform keys. The grid uses the cloth's original UVs so deformation is visible. The swatch has 391 vertices. Five 125 Hz simulation ticks separate consecutive 25 fps frames.

## Set up an animated obstacle

```rust
use ironshot::{
    Transform, animation::{Channel, Keyframe}, geometry, glam::Vec3,
    simulation::{ClothGrid, MeshCollider, World},
};
use std::{sync::Arc, time::Duration};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut world = World::cloth(ClothGrid::default())?;
    let die = Arc::new(geometry::cuboid(Vec3::new(0.6, 0.3, 0.45))?);
    let lift = Channel::new([
        Keyframe::new(Duration::ZERO, Transform::IDENTITY),
        Keyframe::new(Duration::from_secs(1), Transform {
            translation: Vec3::Y * 0.25,
            ..Default::default()
        }),
    ])?;
    let mut obstacle = MeshCollider::new(die.clone());
    obstacle.motion = Some(lift.clone());
    obstacle.thickness = 0.003;
    obstacle.friction = 0.5;
    obstacle.restitution = 0.;
    obstacle.solid = true;
    world.add_mesh(obstacle)?;

    let mut solver = world.solver()?;
    let time = Duration::from_millis(600);
    solver.seek(time)?;
    let cloth = solver.mesh()?;
    let die_matrix = lift.sample(time).matrix();
    println!("{} sheet vertices at {:?}", cloth.positions().len(), die_matrix);
    Ok(())
}
```

Add individual particles with `World::add_particle`. Pins and particles with zero inverse mass remain fixed. A particle-only world exposes `solver.particles()`. The cloth mesh exported by `solver.mesh()` excludes any extra particles.

## Match the geometry

- Use metres and seconds. `thickness` is a world-space clearance around faces, edges and corners. The default is 1 mm. Zero clearance is supported, but a positive value gives a more stable resting side for thin sheets.
- Meshes are two-sided. For a closed, outward-wound mesh set `solid = true` to move initially embedded particles to the closest boundary before integration. Check winding after mirrored transforms. Open, inverted or non-manifold surfaces cannot reliably define an interior.
- Set `transform` to an affine instance matrix. For deforming geometry, call `set_vertices(time, positions)` before adding the collider. Each key must contain finite positions in the original vertex order. Keys interpolate linearly starting from the base mesh at zero. A key at an existing time replaces it. The final key holds.
- The solver applies local vertex deformation, the fixed matrix, the `motion` channel and finally optional `angular_velocity` around the channel's translation. Sample `positions_at(time)` for the resulting world-space positions. Applying the render instance transform again would double the motion.
- Friction limits tangential velocity change relative to the moving contact point. Restitution ranges from zero for no bounce to one for an elastic normal response. A static overlap correction alone does not create a rebound.

## Accuracy and cost

A triangle bounding volume hierarchy is built once per solver. Animated surfaces refit the hierarchy using the swept vertex bounds of each tick. For moving points the solver tests the continuous distance to each candidate triangle, including its edges and vertices. For cloth it also tests moving edge pairs and obstacle vertices against cloth triangle interiors. A narrow tool can therefore lift the middle of a coarse cloth panel even when it misses every cloth vertex. Contact corrections are distributed by barycentric weights and inverse mass.

The solver uses double precision for contact calculations and stores particle state in single precision. For a steady impeller, set `obstacle.angular_velocity = Vec3::Z * 125.0` to turn about world Z at 125 rad/s. Use the static transform to offset a blade from the pivot. A full revolution can start and finish at identical poses. A rotation channel follows shortest arcs between keys, so use intermediate keys to specify its direction through a large turn.

The solver splits a tick at transform and shape keys and subdivides large turns. The swept bounds include the deviation from the chord. Within a slice, rotation follows a circular arc, simultaneous linear scale and vertex deformation produce a quadratic path, and contact uses instantaneous material velocity. Eased channels are sampled in segments. Increase the tick rate for sharper changes in speed or conflicts between constraints. With moving meshes a fractional seek solves a private copy up to the requested time. Static scenes interpolate solved states.

`solver.contact_stats()` reports candidate counts and projected features across the most recently evaluated tick. Repeat projections of one feature count separately. `world.mesh_contact_limit` defaults to two million candidate pairs per tick. An excess returns `SimulationError::ContactBudget`. Reduce tessellation on the collision proxy or increase the budget when needed.

The continuous search allows 24 separating-plane advances per linear feature pair or 64 per curved pair. A tick can contain up to 1,024 motion slices. Unresolved curved sweeps and excessive slicing return `SimulationError::ContactBudget`. The solver revisits contacts during each constraint sweep and keeps up to three normal directions per feature and collider for velocity response. Tangencies, degenerate triangles, abrupt motion and conflicting pins can still leave overlap. This is a preview model with prescribed obstacles. It does not solve cloth self-contact, tearing, or stresses for manufacturing certification.

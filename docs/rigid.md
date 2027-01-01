# Continuous rigid-body collisions

`World` uses meters, kilograms, seconds, and positive Y up. By default the
solver checks contacts at fixed tick boundaries. Turn on continuous collision
detection (CCD) for fast parts that could cross a thin obstacle within a tick.

```rust
use ironshot::{
    glam::{Vec3, vec3},
    rigid::{Body, CcdOptions, Shape, World},
};
use std::time::Duration;

fn main() -> Result<(), ironshot::rigid::RigidError> {
    let mut world = World::default();
    world.ticks_per_second = 40;
    world.floor = None;
    world.gravity = Vec3::ZERO;
    world.ccd = Some(CcdOptions::default());
    world.add_body(Body {
        mass: 0.,
        shape: Shape::Box { half: vec3(0.002, 0.5, 0.2) },
        ..Default::default()
    })?;
    let ball = world.add_body(Body {
        position: Vec3::NEG_X * 0.75,
        velocity: Vec3::X * 90.,
        shape: Shape::Sphere { radius: 0.025 },
        restitution: 0.8,
        ..Default::default()
    })?;
    let mut solver = world.solver()?;
    solver.seek(Duration::from_millis(9))?;
    assert!(solver.bodies()[ball].velocity.x < 0.);
    Ok(())
}
```

For a scene instance use `world.attach(instance, body)` and then
`solver.apply(&mut scene)` after seeking. A zero mass makes an obstacle
static. Moving parts can collide with other moving parts. Register a convex
solid via `world.convex_shape(&mesh)?`. Its mesh must be closed, outward
wound and centered at its center of mass. A fracture shard already provides
that mesh through `shard.body(&mut world)?`.

## Reproduce a sub-tick bounce

```sh
cargo run --release --no-default-features --example impact
```

A 25 mm radius ball travels 2.25 m per tick toward a 4 mm thick plate. Its
center starts at −0.75 m and first touches the plate at −0.027 m, about
8.033 ms into the 25 ms tick. Restitution of 0.8 gives a −72 m/s rebound.
The example checks the final position against that analytic result.

| Time | Discrete X | Swept X | Swept velocity along X |
| ---: | ---: | ---: | ---: |
| 8 ms | −0.0300 m | −0.0300 m | 90 m/s |
| 9 ms | 0.0600 m | −0.0966 m | −72 m/s |
| 25 ms | 1.5000 m | −1.2486 m | −72 m/s |

## How a tick works

The solver first resolves existing contacts. Swept world-space bounds
select pairs that may meet during the remaining interval. For fixed
orientations and constant relative velocity, the pair tests use the
following geometry.

- Sphere pairs use a quadratic first-entry root for their relative motion.
- Sphere casts against boxes and convex meshes test offset faces, finite
  edge cylinders, and spherical vertex caps. This distinguishes a corner
  near miss from a hit on the expanded bounding box.
- Two polyhedra use a moving separating-axis test. The overlap intervals
  along face normals and edge cross products must have a common time.
- Floor impacts use the lowest point of the current shape and solve the
  constant-acceleration height equation.

The earliest impact splits the tick. The normal, friction, spin and rebound
come from the same contact solver used for ordinary contacts. After the
impulse the solver sweeps the remaining time using the new velocities.
This handles several impacts in a tick. A small numerical margin lets the
single-precision contact solver recognize a hit after rounding.

Releases and scheduled impulses occur once at the first whole tick at or
after the requested time. CCD evaluates a fractional seek on a private
copy through the requested instant. This keeps both legs of a bounce visible.
Rewinding replays the fixed ticks from the initial state.

## Accuracy and cost

- Rotation and curved paths use adaptive intervals. Each interval freezes
  orientation for the sweep and integrates actual rotation before the
  contact solve. Body pairs approximate gravity with a chord. These
  approximations can miss grazing contacts, especially for a rapidly
  spinning thin part.
- `motion_fraction` defaults to 0.2 and accepts values in (0, 0.5]. It
  limits estimated rotational travel at the outer radius and the gravity
  chord error relative to a moving shape's inner radius. Reduce it or
  increase the tick rate for finer resolution.
- `max_substeps` defaults to 256 per tick. A crowded chute or a spinning
  slender part can hit this limit. The solver returns `RigidError::CcdBudget`
  if it cannot finish a tick. Increase the budget or the tick rate.
- The most restrictive moving part sets the interval for the entire world.
  Detailed convex meshes cost more because pairs test edge cross products.
  Use a box where it describes the part well. Concave triangle meshes
  require convex decomposition outside the solver.

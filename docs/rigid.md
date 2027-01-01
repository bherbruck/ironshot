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

## Moving parts with holes and recesses

When the clearance through a bore matters, register the triangle boundary
of the actual solid. Both parts can rotate and translate. A mesh can meet
another mesh, a sphere, a box, a convex hull or the horizontal floor.

```rust
use ironshot::{Scene, rigid::{CcdOptions, RigidError, World}};
use std::time::Duration;

// The first instance is a 2 kg moving tool. The second is a 0.5 kg part.
fn assemble(scene: &mut Scene) -> Result<(), RigidError> {
    let mut world = World::default();
    world.floor = None;
    world.ccd = Some(CcdOptions::default());
    for (part, mass, speed) in [(0, 2., -1.5), (1, 0.5, 0.25)] {
        let instance = &scene.instances[part];
        let mut body = world.mesh_body(instance, mass)?;
        body.velocity.y = speed;
        world.attach(instance, body)?;
    }
    let mut solver = world.solver()?;
    solver.seek(Duration::from_millis(200))?;
    solver.apply(scene)
}
```

`mesh_body` bakes the instance's full linear transform into the collision
mesh, including nonuniform scale, shear and reflection. It places the
rotation center at the volume centroid. For many copies of a part with
identical geometry and scale, register one `world.mesh_shape(&mesh)?`
and reuse that shape with each body's own rotation and position. Place
each body at its center of mass. `world.mesh_properties(shape)` exposes
the source centroid offset, volume and inertia tensor per kilogram for
uniform density. Shape handles belong to the world that created them.

Supply a closed, non-self-intersecting boundary with outward winding.
The collision copy welds identical positions across shading seams, checks
for opposite directed edges and rejects degenerate triangles and invalid
mass properties. Small gaps in exports need repair before registration.
The loader cannot verify self-intersections or the orientation of every
nested shell. Use [mesh contact](mesh-contact.md) for cloth and particles
against open triangle sheets.

### Follow an impact through a frame

```sh
cargo run --release --features cli --example rigid_mesh -- collar.gif
cargo run --release --features cli --example rigid_mesh -- collar.png 12
```

The blue probe passes through the moving collar. The orange probe hits
its rim at about 402.28 ms and transfers 1.662 N·s. The off-center strike
tilts the collar. The graduation marks are separate visual instances
linked to the same body with `world.bind`. The GIF shows 22 frames at
25 fps, starting at 120 ms. The PNG uses a zero-based frame number.

`solver.impacts()` returns contacts with penetration or positive normal
impulse for the last completed tick. A fractional CCD seek reports the
partial tick instead. The slice is replaced on the next seek. To collect
every impact, sample every physics tick, as the example does. Filter on
`normal_impulse` to ignore weak resting contacts. Each record provides an
absolute time, world point and normal, overlap depth and the resolved
normal and friction impulses. `impact.impulse()` acts on body `a`. Its
negative acts on `b`, which is `None` for the floor.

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
- Two convex polyhedra use a moving separating-axis test. The overlap intervals
  along face normals and edge cross products must have a common time.
- Triangle solids use a shared local-space bounding volume hierarchy.
  The sweep tests vertices against faces in both directions and pairs
  of sharp edges. The discrete solver uses signed surface distances
  and samples edge intervals between boundary crossings, so long thin
  bars can meet even when all endpoints stay outside. Each body pair
  involving a triangle solid contributes at most 24 contacts per solve.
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

## Turning impellers and narrow clearances

Give a free rigid body a world-space angular velocity in radians per
second. Keep CCD enabled when a blade can cross the target and clear it
again within one tick. The following part turns five radians in 50 ms.
The incoming probe misses its first pass.

```rust
use ironshot::{geometry, glam::{Vec3,vec3}, rigid::{Body,CcdOptions,Shape,World}};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut world = World::default();
    world.gravity = Vec3::ZERO;
    world.floor = None;
    world.ticks_per_second = 20;
    world.ccd = Some(CcdOptions::default());
    let mesh = geometry::cuboid(vec3(2., 0.0016, 0.09))?;
    let blade = world.mesh_shape(&mesh)?;
    world.add_body(Body {
        shape: blade,
        angular_velocity: Vec3::Z * 100.,
        friction: 0.,
        ..Default::default()
    })?;
    let axis = vec3(4_f32.cos(), 4_f32.sin(), 0.);
    world.add_body(Body {
        shape: Shape::Sphere { radius: 0.02 },
        position: axis * 1.35,
        velocity: -axis * 12.,
        mass: 0.015,
        restitution: 0.1,
        ..Default::default()
    })?;
    let mut solver = world.solver()?;
    solver.seek(Duration::from_millis(50))?;
    println!("first impact at {:?}", solver.impacts()[0].time);
    Ok(())
}
```

The expected first touch is about 39.76 ms. The rotation tests compare
the result with the root of the moving probe's distance to the blade
face. They also distinguish a 0.15 mm tip graze from an equal radial
miss on a one-meter blade. Run them with
`cargo test --release --no-default-features --test rotation`.

The [impeller example](../examples/impeller.rs) renders a larger probe
and a thicker blade for visibility. Its first impact occurs at 38.66 ms.
The GIF shows one millisecond per frame, all within a single physics tick.
The scale behind the rotor and hub markings are visual references.

```sh
cargo run --release --example impeller -- sweep.gif
cargo run --release --example impeller -- sweep.png 40
```

Rotating boxes, hulls and triangle solids use curved vertex-face and
edge-edge sweeps. A padded endpoint box selects candidate faces. Its
padding includes the maximum deviation from the chord in the target's
rotating frame. The narrow phase samples both actual orientations and
the instantaneous speeds of the closest features. It advances only as
far as the current separating plane and an acceleration bound allow.
Floor tests likewise trace rotating vertices. Steady principal-axis
spin follows a circular arc. For asymmetric free flight the sweep uses
the rigid integrator's angular midpoint approximation at each trial time.

For a motor with prescribed speed driving cloth or particles, see
[mesh contact](mesh-contact.md). That solver keeps the rotor on its
authored path. The rigid solver above transfers momentum to both parts.

## Accuracy and cost

- Translating primitive and convex pairs with fixed orientations use a
  chord for relative gravity. Curved mesh sweeps include acceleration.
  Very small clearances remain sensitive to floating-point scale, the
  contact tolerance and the integration error of a tumbling body.
- A rotating pair already in contact uses the ordinary contact solver
  on each bounded angular interval. Sweeps resume
  after separation. Increase the tick rate for contacts that separate
  and reengage within this interval, such as closely spaced teeth.
- `motion_fraction` defaults to 0.2 and accepts values in (0, 0.5]. It
  caps angular intervals in radians and limits the gravity chord error
  relative to a moving shape's inner radius. Reduce it or
  increase the tick rate for finer resolution. Meshes use volume divided
  by surface area as a thickness estimate. A thin local feature can be
  much smaller than that estimate. Start parts separated, since deep
  intersections can have several competing exit directions.
- `max_substeps` defaults to 256 per tick. A crowded chute or a spinning
  slender part can hit this limit. The solver returns `RigidError::CcdBudget`
  if it cannot finish a tick. Increase the budget or the tick rate.
- The most restrictive moving part sets the interval for the entire world.
  Detailed convex meshes cost more because pairs test edge cross products.
  Use a box where it describes the part well.
- `mesh_margin` adds clearance in meters to body pairs involving a
  triangle solid. It defaults to zero. `mesh_test_limit` bounds the
  number of triangle visits across pairs and sweeps within a tick
  (default 2,000,000). On `RigidError::MeshBudget`, simplify dense
  collision meshes or raise that limit. Bind the full render geometry
  to a simpler solid when small features have no effect on clearance.

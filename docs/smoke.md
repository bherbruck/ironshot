# Smoke and fire around moving parts

The [rotary burner](../examples/moving_smoke.rs) turns three tangential fuel jets around a common shaft. One motion function drives the visible assembly, solid boundaries and local gas outlets. The [stationary burner](../examples/plume.rs) shows a flame flowing around a fixed probe.

```sh
cargo run --release --example moving_smoke -- rotor.png 1.15
cargo run --release --example moving_smoke -- draft.png 1.15 draft
cargo run --release --example plume -- probe.png 1.65
cargo test --release --lib --no-default-features smoke:: -- --nocapture
```

The second argument selects an absolute time in seconds. Use `draft` to preview the motion with half as many samples along each grid and image axis. Coarser voxels change the simulated flow. The simulation and CPU composite run without optional features. The moving example writes a PNG with the default features or with `--no-default-features --features import`.

## Let a jet move a rigid part

The [free vane example](../examples/gas_vane.rs) holds a 55 g vane in front of an off-center jet until 160 ms, then releases it. Every subsequent change in the vane's momentum comes from pressure. By 540 ms it has traveled about 10 cm along X and is rotating at roughly −2.6 rad/s around Z. The example prints position, angular velocity and the most recent pressure impulse.

```sh
cargo run --release --example gas_vane -- vane.png 0.54
cargo run --release --example gas_vane -- vane.gif
cargo test --release --no-default-features --test smoke_coupling
cargo test --release --no-default-features --lib smoke::coupling -- --nocapture
```

Use `Plume::coupled` when the pose depends on the flow. The rigid world and plume must use the same positive tick rate. Give each linked part one signed distance field in its center-of-mass frame and a bounding radius in meters. A union of several fields can describe one compound part. The collision geometry used for [rigid contacts](rigid.md) can differ from this gas boundary.

```rust
use ironshot::{
    geometry::sdf::Sdf,
    glam::{Vec3, vec3},
    rigid::{Body, Shape, World},
    smoke::{GasBody, Plume},
};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let plume = Plume {
        sources: vec![],
        wind: 1.8 * Vec3::X,
        ..Default::default()
    };
    let mut world = World::default();
    world.ticks_per_second = plume.ticks_per_second;
    world.gravity = Vec3::ZERO;
    world.floor = None;
    let half = vec3(0.07, 0.27, 0.18);
    let id = world.add_body(Body {
        shape: Shape::Box { half },
        mass: 0.08,
        position: vec3(-0.2, 0.5, 0.),
        ..Default::default()
    })?;
    let field = Sdf::rounded_box(Vec3::ZERO, half, 0.)?;
    let links = [GasBody::new(id, field, half.length())];
    let mut shot = plume.coupled(&world, &links, 1.2)?;
    shot.seek(Duration::from_millis(125))?;
    let load = shot.impulses()[id];
    let force = load.linear * f32::from(plume.ticks_per_second);
    println!("mean force {force} N, pose {:?}", shot.rigid().bodies()[id]);
    Ok(())
}
```

The last argument to `coupled` is the constant carrier gas density in kg/m³. `Source::density` controls the visible tracer. An empty plume in a crosswind still pushes the vane. Local outlets in `GasBody::sources` inherit the velocity and orientation of the simulated part. Keep using `Plume::solver_with_motion` when an authored path must determine the pose.

Call `shot.seek(t)` once for both systems. `shot.rigid().apply(&mut scene)` updates attached geometry, then `shot.gas().composite(...)` draws the volume. Read contact impulses from `shot.rigid().impacts()` and pressure impulses from `shot.impulses()[body_id]`. The latter sums both pressure projections over every substep of the last tick. Multiply by the tick rate to obtain average force in N or torque in N·m. Torque is measured about the moving center of mass in world axes. A held or zero-mass body reports the pressure load carried by its support. Unlinked parts remain available for rigid collisions and receive zero gas load.

### Momentum balance

Each pressure projection solves for air and rigid velocities together. A fluid cell with integrated pressure potential `q` transfers `ρ h³ q n` of momentum across a blocked face. Here `h` is cell width and `n` points from gas into solid. The moment arm crossed with this impulse gives the angular impulse. Each pressure update also updates the wall speed seen by subsequent rows. Including the inverse mass and rotated inverse inertia in the pressure diagonal keeps light bodies responsive to the inertia of displaced air.

The conservation test sums momentum on every independent staggered air face, including the open ends, and adds the body's linear and angular momentum. It checks both residuals below 10⁻⁷ in SI units after one pressure projection. The piston test checks the reverse transfer. A 125 g piston initially traveling at 2 m/s slows to about 1.17 m/s in 25 ms while air ahead reaches about 0.85 m/s.

Conservation applies to the pressure exchange on a given occupancy grid. The open domain allows momentum to escape. Wind, gravity, buoyancy, drag, source injection and fixed supports exchange momentum with the environment. Local outlets have externally supplied momentum and no separate nozzle recoil. Semi-Lagrangian transport and changing voxel occupancy can also change total momentum. The walls impose normal velocity with free tangential slip. This model omits viscous shear and compressible shocks.

Rigid contact, pressure and transport run in separate stages. Fast impacts can require a higher shared tick rate. The coupled solver resamples its travel bound after every pressure update. It reports `CouplingError::Motion` for more than 32 slices or a sudden sweep larger than one cell, and resets both systems on step failure. Pressure iteration count controls the remaining divergence. Increase it for very light parts, trapped air or narrow gaps.

## Put a moving nozzle in a shot

```rust
use ironshot::{
    geometry::sdf::Sdf,
    glam::{Vec3, vec3},
    smoke::{Kinematics, MovingBody, Plume, Source},
};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = Plume {
        sources: vec![], // replace the default stationary emitter
        ..Default::default()
    };
    let nozzle = Sdf::cylinder(Vec3::NEG_Y * 0.15, Vec3::ZERO, 0.09)?;
    let initial = Kinematics {
        position: vec3(-0.3, 0.32, 0.0),
        velocity: Vec3::X * 0.35,
        angular_velocity: Vec3::Z * 0.4,
        ..Default::default()
    };
    let mut body = MovingBody::solid(nozzle, 0.18, move |t| initial.advance(t));
    body.sources.push(Source {
        center: Vec3::Y * 0.065,
        radius: 0.12,
        fuel: 0.8,
        heat: 0.65,
        density: 0.15,
        premix: 0.5,
        ..Default::default()
    });

    let bodies = [body];
    let mut shot = config.solver_with_motion(&bodies)?;
    shot.seek(Duration::from_millis(375))?;
    let pose = bodies[0].pose(shot.seconds());
    let outlet = pose.matrix().transform_point3(bodies[0].sources[0].center);
    println!("outlet {:?}, pressure {:?}", shot.sample(outlet), shot.pressure_stats());
    Ok(())
}
```

The solid uses a local signed distance field with negative distances inside. Its radius must enclose the entire field's solid region around the local rotation origin. The solver bounds voxelization and angular travel with this radius. Use `MovingBody::emitter` for an outlet without a solid. Fixed obstacles in `Plume::obstacles` and world-space outlets in `Plume::sources` can coexist with moving bodies.

Each local source rotates with its parent. Its velocity, including any turbulence, is rotated into world space. The solver adds the parent's velocity at the injection point, including angular motion. Ambient wind applies to gas transport. Place the emission footprint just outside the solid because occupied cells reject injection. The source start and duration refer to the simulation clock.

## Animate and render

The motion callback takes absolute seconds. Return the world position, unit quaternion, linear velocity and world angular velocity in radians per second. For a position and orientation track use `Kinematics::from_path(t, |s| (position(s), orientation(s)))`. It estimates velocity from samples one millisecond apart on each side. Use explicit velocities near abrupt changes. Keep callbacks deterministic and continuous.

Keep the solver between frames. A backward seek resets to time zero and replays. Use `body.pose(shot.seconds()).matrix()` to place the scene mesh at the last completed simulation tick. Enable linear RGB on the frame before drawing opaque geometry. Call `shot.composite(&mut frame, &camera, &scene.lighting, volume)` after geometry and before post-processing. The composite respects scene depth and leaves picking keys intact. The signed distance field alone does not draw a visible part.

Smoke density controls extinction. Heat above the ignition threshold lets fuel react with available oxidizer. Premixing supplies oxidizer with the jet. Burning produces heat, soot, volumetric expansion and visible emission. Set `Volume::emission` to zero for unlit smoke. These are normalized visual parameters, without calibrated gas chemistry.

## Numerical behavior

Each motion substep rebuilds the occupied cells and open pressure neighbours. Static solids win overlaps, then moving bodies in input order. A newly covered cell pushes its contents toward surviving fluid neighbours. Newly uncovered cells start with fresh air. Gas traces stop at the first solid voxel and exclude solid interpolation samples. Rays use the same obstacle mask for directional and area light visibility.

The normal component at a solid face is the projection of `v + omega.cross(point - origin)` onto that face. The pressure solve includes this prescribed flux and the target expansion from burning. It uses red-black successive over-relaxation with zero pressure outside the domain. A projection before advection moves air around moving solids. A second projection enforces the boundary after emission and combustion.

`pressure_stats()` reports the final substep's RMS divergence error in inverse seconds before and after projection, the motion substep count and the number of occupied cells. In the piston test the wall advances at 1.6 m/s. The test requires more than 0.4 m/s air velocity ahead of it and at least a hundredfold residual reduction. A separate test measures normal flux against the exact rigid velocity on a translating, rotating paddle in crosswind.

Use several voxels across thin parts and source radii. Motion sampling targets at most 0.45 cells of travel per substep with a limit of 32 substeps per tick. Increase the tick rate for fast motion. The grid samples solid occupancy at cell centres. It cannot resolve subcell seals or guarantee mass conservation when a cavity closes. Prescribed motion receives no reaction forces. Rendering uses single scattering.

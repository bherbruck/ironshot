# Smoke and fire around moving parts

The [rotary burner](../examples/moving_smoke.rs) turns three tangential fuel jets around a common shaft. One motion function drives the visible assembly, solid boundaries and local gas outlets. The [stationary burner](../examples/plume.rs) shows a flame flowing around a fixed probe.

```sh
cargo run --release --example moving_smoke -- rotor.png 1.15
cargo run --release --example moving_smoke -- draft.png 1.15 draft
cargo run --release --example plume -- probe.png 1.65
cargo test --release --lib --no-default-features smoke:: -- --nocapture
```

The second argument selects an absolute time in seconds. Use `draft` to preview the motion with half as many samples along each grid and image axis. Coarser voxels change the simulated flow. The simulation and CPU composite run without optional features. The moving example writes a PNG with the default features or with `--no-default-features --features import`.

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

Use several voxels across thin parts and source radii. Motion sampling targets at most 0.45 cells of travel per substep with a limit of 32 substeps per tick. Increase the tick rate for fast motion. The grid samples solid occupancy at cell centres. It cannot resolve subcell seals or guarantee mass conservation when a cavity closes. Bodies drive the fluid without receiving reaction forces. Rendering uses single scattering.

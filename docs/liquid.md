# Particle liquid and pressure projection

The [pour example](../examples/pour.rs) directs a jet onto a brass sphere. It times simulation, surface extraction and CPU rasterization separately. The last argument selects the simulation time in seconds.

```sh
cargo run --release --example pour -- pour.png 0.48
cargo test --release --lib --no-default-features fluid:: -- --nocapture
```

The example writes a PNG with the default features or with `--no-default-features --features import`. To benchmark without image encoding, run `cargo run --release --no-default-features --example pour`.

## Choose a playhead

`Liquid::solver()` keeps the lightweight contact solver for fast animation previews. `Liquid::flip_solver(Flip::default())` adds a pressure solve for flowing jets, impacts and pools. Both use the same world settings, emitters, signed distance obstacles, timestamps and mesh functions. For a large shallow pool with porous banks, see [shallow water](water.md).

```rust
use ironshot::{
    fluid::{Emitter, Flip, Liquid},
    geometry::sdf::Sdf,
    glam::vec3,
};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let world = Liquid {
        emitters: vec![Emitter::default()],
        obstacles: vec![Sdf::sphere(vec3(-0.04, 0.1, 0.0), 0.055)?],
        ..Default::default()
    };
    let mut shot = world.flip_solver(Flip {
        spray_rate: 20.0,
        ..Default::default()
    })?;
    shot.seek(Duration::from_millis(360))?;
    if let Some(stats) = shot.projection() {
        println!("RMS divergence {} -> {} /s",
            stats.divergence_before, stats.divergence_after);
    }
    if let Some(surface) = shot.volume_mesh(world.spacing * 0.5)? {
        println!("{} triangles", surface.indices().len());
    }
    println!("{} spray tracers", shot.spray().len());
    Ok(())
}
```

Keep one playhead across frames. Forward seeks reuse the grid and advance only the missing ticks. An earlier timestamp resets marker positions, spray and seed, then replays. A seek before the first emission returns an empty marker slice and `None` from either mesh function.

Positions are Y-up in metres, times in seconds and velocities in metres per second. Each marker represents `spacing.powi(3)` cubic metres for an initially cubic arrangement. A nozzle with radius `r` and speed `v` needs approximately `pi * r * r * v / spacing.powi(3)` markers per second to form a continuous stream. Increase the number of physics ticks per second if the solver reports that a step is too large.

## How the pressure pass works

1. Transfer marker velocities with trilinear weights to a staggered grid. Each velocity component lives on its corresponding cell face. Extend missing face samples from the opposite side of a wet cell.
2. Classify wet cells from marker positions. Air has zero pressure. Tank walls and static obstacles have zero normal flux. The solver samples obstacle distance at both cell centres and face centres to detect barriers between adjacent wet cells.
3. Solve the pressure Poisson equation with Jacobi-preconditioned conjugate gradients. The divergence operator and pressure gradient use the same face mask and per-axis grid spacings. Only occupied cells contribute unknowns. Check the reported residual when choosing a pressure iteration limit.
4. Use projected velocity to move the markers. For the velocity carried to the next tick, PIC interpolates the new velocity directly. FLIP adds the change in grid velocity to the original particle velocity. The default blend is 92% FLIP. Lower `flip_ratio` for stronger damping.
5. Relax crowded marker positions, project them out of signed distance obstacles, then apply pairwise viscosity and cohesion. With spray enabled, local velocity variation near exposed faces also seeds short-lived ballistic tracers.

`Flip::cell_width` is measured in marker spacings. The default of two gives about eight markers per fully occupied cell. The dense grid including its solid border is limited to 2,097,152 cells. Reduce the tank bounds before coarsening the grid. Small obstacles and narrow channels need enough samples to resolve their shape.

Spray is off by default. Set `spray_rate` to the maximum births per exposed marker per second and `spray_threshold` to the minimum local velocity variation in metres per second. The seed controls timing, direction, size and lifetime. Each tracer moves under gravity and drag until it expires, crosses a solid or returns to the pool. The example draws them with one shared sphere mesh.

## Interpret the numbers

- `projection()` reports the last substep's RMS grid divergence before and after pressure projection, measured in inverse seconds. This is a numerical check on the velocity grid. Later particle transfers, boundary contacts and marker redistribution introduce fresh divergence.
- `marker_volume()` counts equal-volume markers. It changes with emission. Spray is visual only and adds no simulated mass. `occupied_volume` counts whole wet cells, so partially occupied boundary cells can overstate the amount of water.
- `mesh(voxel)` reconstructs a fixed density level quickly. `volume_mesh(voxel)` additionally fits the density threshold to marker volume by measuring the clipped tetrahedra used by the surface extractor. This controls global mesh volume. Small disconnected drops can shrink or disappear, and an overfilled vessel may lack space to match the target.
- The numerical tests include a compressing block with a free surface, a closed tank divided by a wall, a translating block and a jet hitting a sphere. They measure signed triangle volume independently of the fitting routine. The impact test checks that the fitted mesh is within 0.1% of emitted marker volume at three sample times.

The simulation uses a static grid and a cell-based liquid boundary. It approximates unresolved droplets and thin sheets. It does not solve air pressure, moving solid feedback or viscous boundary layers. The example uses a glossy tinted preview material. For refraction, use the closed mesh with a transmissive material and the CPU path tracer.

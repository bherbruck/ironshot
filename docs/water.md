# Shallow water, spray and wet surfaces

The [water example](../examples/water.rs) renders two impacts near a porous bank with the CPU rasterizer. The optional second argument selects an absolute time in seconds. At 0.32 seconds, the first impact has left a wet patch and the second is still throwing spray.

```sh
cargo run --release --example water -- shore.png 0.32
cargo test --release --lib --no-default-features water::
```

The example writes a PNG with the default features or with `--no-default-features --features import`. The [simulation](../src/water.rs) and mesh extraction work without optional features.

## Animate a pool

```rust
use ironshot::{Instance, Material, Scene};
use ironshot::glam::{Vec3, vec2};
use ironshot::water::{Impact, ShallowWater, WetFilm};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pool = ShallowWater {
        cells: [96, 72],
        spacing: 0.01,
        origin: vec2(-0.48, -0.36),
        level: 0.045,
        film: WetFilm {
            retention: 0.00035,
            capacity: 0.0007,
            absorption: 1.2,
            diffusivity: 0.00008,
            ..Default::default()
        },
        impacts: vec![Impact {
            at: Duration::from_millis(150),
            center: vec2(-0.07, 0.02),
            volume: 0.00018, // 180 mL
            velocity: Vec3::new(0.3, -4.1, 0.0),
            seed: 19,
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut shot = pool.solver()?;
    shot.seek(Duration::from_millis(300))?;

    let mut scene = Scene::default();
    let water = Material {
        albedo: Vec3::new(0.015, 0.16, 0.25),
        roughness: 0.09,
        base_ior: 1.333,
        ..Default::default()
    };
    scene.push(Instance::new(shot.bed_mesh()?, Material::default()));
    for mesh in [shot.surface_mesh(0.0001)?, shot.spray_mesh()?]
        .into_iter().flatten()
    {
        scene.push(Instance::new(mesh, water));
    }
    Ok(())
}
```

Keep the solver between frames. Call `seek` with absolute timestamps and replace the animated meshes in the scene. The bed's geometry is static. Rebuild its textures when the film changes.

At the default 120 ticks per second, a 24 fps shot advances five ticks per frame. The solver samples the last complete tick at or before the requested time. An event fires on the first tick at or after its timestamp. Events at zero are active immediately. Events sharing a timestamp keep their input order. Rewinding resets to the initial state and replays the same substeps and seeded droplets. Long backward seeks cost more than short forward advances.

## Set the shape and initial water

- Coordinates use metres, seconds and positive Y up. The domain spans X and Z. The low edge is `origin`, and samples lie half a cell inside the edges.
- `cells` gives 2 to 1024 cells per axis. A row advances in X. Increasing the row number advances in Z. The index is `z * width + x`.
- Supply one bed elevation per cell in `bed` or leave it empty for a flat base. With no explicit `depth`, water fills to the horizontal elevation `level`. A bed above the waterline starts dry. An explicit depth field overrides the initial level and can create a dam break.
- The tank has closed, reflecting boundaries. Raised bed cells can block flow or be overtopped. The solver uses a first-order finite-volume shallow-water update with hydrostatic reconstruction, drag and adaptive stability substeps. It resolves one free surface per cell. Fine ripples dissipate on coarse grids.

## Connect splashes and materials

Each `Impact` adds its declared volume in cubic metres. Set its downward velocity and footprint radius in metres. The horizontal velocity stretches the footprint. A clipped footprint at a tank edge still receives its allocated volume. The `spray` fraction travels as ballistic parcels. Each parcel returns its volume on the first surface contact. The velocity stretches its rendered ellipsoid. Use `shot.volume()` to measure water in the pool, film, pores and spray together.

The mobile depth carries a foam tracer. `foam_map()` returns its concentration as a grayscale linear texture. `surface_mesh(cutoff)` clips the open water sheet at an interpolated depth in metres. It returns `None` when no triangles survive. Keep the cutoff small enough to retain puddles. The example uses a glossy opaque material because an open sheet lacks an exit surface for refraction.

The film holds a thin coating under the moving layer and on newly exposed ground. `retention` and porous `capacity` are equivalent water depths. Absorption transfers water to the pores, and capillary diffusion moves absorbed water between neighbours. Optional `drift` transports retained film in the XZ plane. `evaporation` removes metres per second from the coating and then pore moisture. A zero evaporation rate preserves total water up to floating-point roundoff.

For a stain on a vertical UV plate, start with a dry flat bed, use `spray: 0.0`, choose a retention depth large enough for the deposit and set `drift: vec2(0.0, 0.12)` for downward streaking. Map the resulting `wetness_map()` to the plate's UVs. The texture is a linear grayscale mask. Sample with `TextureMap::sample_data` or read each cell's `wetness` to darken albedo and reduce roughness as the example does. This is a mapped film effect. The spray solver collides with the XZ bed and water surface only.

## Limits

This model is intended for previews of shallow pools, splashes and wet materials. Droplets do not collide with one another. The solver does not resolve overturning waves, enclosed air or general mesh collisions. For a free-falling pour around a 3D object, use the [particle liquid solver](../src/fluid.rs). The water timeline is a Rust API.

A shot can request up to 100,000 droplets across all impacts and seek up to ten million ticks. A tick that needs more than 256 stability substeps returns `WaterError::Step`. Increase the tick rate, reduce velocity or diffusivity, or use a coarser grid.

# Tracing heterogeneous volumes

Attach a `VolumeGrid` to a prepared CPU path tracer to put gas in the same light transport calculation as surfaces, glass and hair. Use this for smoke reflected by a part, a beam through dusty air or a glowing plume behind a partially transparent panel. The [burner example](../examples/volume.rs) traces a simulated hot plume and a second mist layer with a different scattering law.

```sh
cargo run --release --example volume -- plume.png 48 480 1520
```

The four arguments select PNG output, samples per pixel, width and simulation time in milliseconds. The CLI feature supplies the PNG encoder. The trace API also works with default features disabled. For an interactive preview, try 4 samples and a width of 256.

## A density field in world space

```rust
use ironshot::{
    Camera, Frame, PathTracer, Scene,
    glam::{Vec3, vec3},
    trace::{Phase, VolumeGrid, VolumeMedium},
};

fn render(scene: &Scene, camera: &Camera, frame: &mut Frame)
    -> Result<(), ironshot::trace::VolumeError>
{
    let fog = VolumeGrid::from_fn(
        vec3(-2., 0., -2.),
        vec3(2., 1., 2.),
        [64, 16, 64],
        VolumeMedium {
            absorption: vec3(0.18, 0.12, 0.08),
            scattering: 0.65,
            phase: Phase::HenyeyGreenstein(0.35),
        },
        |p| (-4. * p.y).exp(),
    )?;
    let tracer = PathTracer { samples: 16, bounces: 3, seed: 0 };
    let shot = tracer.prepare(scene).with_volume(fog);
    frame.enable_linear();
    shot.render(camera, frame);
    Ok(())
}
```

The corners are the outer faces of an axis-aligned box. Every cell is constant. `from_fn` calls the field once per cell center. Return a scalar density or a `Voxel { density, emission }`. To supply your own array, call `VolumeGrid::new(min, max, cells, medium, voxels)` with x changing fastest. The flat index is `x + nx * (y + ny * z)`. Each grid accepts up to 16,777,216 cells. The constructor checks dimensions, data length, phase parameters and finite nonnegative coefficients.

- Density scales both RGB absorption and scalar scattering. Rates are per world unit at unit density. Doubling the size of a model and halving both rates preserves its optical depth.
- Emission is independent scene-linear RGB radiance per world unit. Multiply by density in the field function for a glow proportional to the local amount of gas.
- `Phase::Isotropic` scatters uniformly. `Phase::Rayleigh` favors forward and backward directions equally. `Phase::HenyeyGreenstein(g)` accepts a mean cosine strictly between −1 and 1. Positive values favor the forward direction. `Phase::pdf` returns probability per steradian.
- `grid.transmittance(start, end)` returns the RGB fraction of the original beam reaching the endpoint without a collision. For a uniform unit-density field and distance `d` inside it, this equals `exp(-(absorption + scattering) * d)`.

## Simulation snapshots

The solver and tracer use the same world coordinates. Keep a solver across animation frames, seek it to each shutter time and capture the desired field. The example samples the solver's interpolated density and heat at twice its resolution on each axis. A small animated offset adds finer eddies during sampling, and an artistic heat curve supplies orange emission. For non-emissive smoke, return just the density.

```rust
let domain = ironshot::smoke::Plume::default();
let mut solver = domain.solver()?;
solver.seek(std::time::Duration::from_millis(950))?;
let extent = Vec3::from_array(domain.cells.map(|n| n as f32)) * domain.cell_size;
let smoke = VolumeGrid::from_fn(
    domain.min, domain.min + extent, domain.cells,
    VolumeMedium { scattering: 1.5, ..Default::default() },
    |p| solver.sample(p).density,
)?;
let shot = tracer.prepare(scene).with_volume(fog).with_volume(smoke);
```

Snapshots own their voxel data. Clones share that storage. Call `prepare_cached` to reuse the geometry index across animated frames. Bind all volumes before `with_guiding` and `with_caustics` so training sees the final fields and the photon map only builds once. An existing photon map is rebuilt if a grid is added.

## Light transport

The tracer visits the union of crossed voxel faces in distance order. Local extinction and emission add wherever boxes overlap. The camera may start inside any number of fields. The camera clip planes bound the first segment. Reflections and subsequent scattering events can travel outside the view.

For ordinary camera paths, the tracer integrates the unscattered background, surface visibility and voxel emission along the column. It also samples one collision from the exponential distribution truncated to that column and weights the result by the probability of scattering. This keeps thin haze visible at low sample counts. Paths inside refractive solids and secondary rays use ordinary free flights. In overlapping media, local scattering rates select the phase function. Uniform participating glass and grids can compete for the next interaction.

Directional, point, spot, rectangular, HDR environment and emissive mesh sources illuminate the gas. Shadow connections include surface visibility and grid extinction up to each light. The tracer combines explicit light samples with phase-function samples using multiple importance sampling. The ballistic caustic pass also loses energy to absorption and scattering. Zero bounces permits direct illumination. Increase bounces for multiple scattering, reflected fire or views through a glass shell.

## Passes and compositing

- `render_lighting` and `render_grouped` retain additive scene-linear contributions. Camera-visible grid glow enters `Emission` and the `Environment` source group. Unscattered backdrop enters the `Environment` pass and `Background` source group.
- A path whose first interaction is scattering contributes to `VolumeDirect` or `VolumeIndirect`. A reflected plume follows the first surface's reflection passes. Scattered light retains its originating light group.
- Transparent film combines uncovered surface area with luminance-weighted unscattered transmission. RGB is returned straight. A single alpha cannot encode chromatic transmission exactly. Composite strong color filters against the intended background during tracing. A purely emissive field with no extinction has zero alpha and should be carried as additive RGB.
- Picking, depth and surface mattes still describe geometric surfaces. Volumes have no mesh IDs.

The grid renderer currently runs on the CPU. Emissive voxels are integrated along traced rays and have no separate light sampling distribution, so small bright sources may need additional paths. The last opaque surface uses the tracer's filtered ambient and studio approximation. Opaque subsurface walks retain their own interior material model. For a lightweight overlay on an existing raster frame, the smoke solver's `composite` method remains available.

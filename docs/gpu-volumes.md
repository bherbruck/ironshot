# Heterogeneous volumes on the GPU

The [furnace plume](../examples/volume.rs) uses a hot, emitting simulation
and a second, overlapping mist grid. Start with a small frame to measure
the cost of tracing each voxel on your adapter.

```sh
cargo run --release --features gpu --example volume -- plume.png 8 240 1520 gpu
```

The arguments are the output path, samples per pixel, image width,
simulation time in milliseconds and backend. Use `ray-query` for
experimental hardware triangle traversal with compute fallback. The voxel
integrator uses the same WGSL on either path. Use `cpu` to compare the
[Rust implementation](volumes.md).

## Compare the same plume

| CPU | Vulkan compute | Vulkan ray queries |
| --- | --- | --- |
| ![CPU plume](compare/volume-cpu.png) | ![Compute plume](compare/volume-gpu.png) | ![Ray-query plume](compare/volume-query.png) |

The published frames use 240 × 300 pixels, 32 samples, two bounces, seed 73,
the same denoiser and bloom, and simulation time 1520 ms. On an RTX 4090
with Vulkan, the compute and ray-query images differed from the CPU by
1.274 RGB levels out of 255 on average. Both had block SSIM 0.959. The
largest single-channel difference was 165 at (91, 291) on the table.
These are stochastic renders of one scene. The first invocation included
pipeline creation and was slower than CPU rendering in both GPU modes.

```sh
cargo build --release --features gpu --example volume
target/release/examples/volume cpu.png 32 240 1520 cpu
target/release/examples/volume compute.png 32 240 1520 gpu
target/release/examples/volume query.png 32 240 1520 ray-query
ironshot measure compute.png cpu.png
ironshot measure query.png cpu.png
```

## Attach a snapshot

```rust
use ironshot::{
    Camera, Frame, Renderer, Scene,
    glam::{Vec3, vec3},
    gpu::trace::GpuPathTracer,
    trace::{Phase, VolumeGrid, VolumeMedium, Voxel},
};

fn render(
    scene: &Scene, camera: &Camera, frame: &mut Frame,
) -> Result<(), Box<dyn std::error::Error>> {
    let haze = VolumeGrid::from_fn(
        -Vec3::ONE, Vec3::ONE, [48, 48, 48],
        VolumeMedium {
            scattering: 0.65,
            absorption: vec3(0.1, 0.08, 0.04),
            phase: Phase::HenyeyGreenstein(0.35),
        },
        |p| {
            let density = (1. - p.length_squared()).max(0.);
            Voxel {
                density,
                emission: vec3(0.9, 0.3, 0.05) * density.powi(4),
            }
        },
    )?;
    let mut tracer = GpuPathTracer::headless(16, 3)?;
    tracer.set_volumes(&[haze])?;
    tracer.render_frame(scene, camera, frame)?;
    Ok(())
}
```

`set_volumes` replaces the entire list. Pass `&[]` to remove every grid.
Clones share immutable voxel storage, so rebinding the same snapshots
keeps progressive samples. Replacing a snapshot restarts accumulation
and uploads the changed scene on the next render. Applications with
their own GPU device can also call `set_volumes` before `encode`.

## Transport

- Every grid is an axis-aligned world-space box of constant-density
  voxels. Density multiplies absorption and scattering per world unit.
  RGB emission specifies radiance per world unit independently of density.
- Rays advance between voxel boundaries. In overlaps the shader adds
  local absorption, scattering and emission before integrating the
  segment. Visibility rays accumulate optical depth through every grid.
- Camera samples integrate the unscattered contribution analytically
  and sample a first collision conditioned on scattering before the next
  surface. This preserves a signal in thin mist. Inside participating
  glass and on subsequent bounces, free flights compete with surface
  hits and the glass medium's own scattering.
- The local scattering rates determine which phase to sample in an
  overlap. Isotropic, Rayleigh and Henyey–Greenstein phases support
  multiple scattering. The direct estimator and continuation share
  phase densities for HDR, area and mesh light sampling. Grid emission
  is integrated along paths. It has no separate light-sampling proposal.
- The bounce budget controls secondary scattering. A final visibility
  ray integrates extinction and self-emission up to the next boundary.
  Dense or highly scattering media generally need more bounces.
- Native lighting capture assigns visible grid emission to `Emission`
  and the environment source group. A camera collision enters the
  volume direct and indirect passes. Light reaching the camera through
  another first interaction retains that interaction's pass and its
  original source group.

## Coverage and limits

Transparent camera misses use one minus the luminance of unscattered
transmittance for alpha. Geometry picks and depth still describe the
nearest visible mesh. Pure emission with zero extinction contributes
additive RGB at zero alpha in linear frame data. Exporters that multiply
straight RGB by alpha discard this special case.

Up to eight grids can overlap. The sum of all axis lengths in voxels
must be at most 16,384. Density-only grids use four bytes per cell.
Grids containing emission use sixteen bytes per cell. Grid data and
material textures share one storage buffer bounded by the device.
Traversal uses 32-bit world coordinates, so keep small cells near the
scene origin. Cost increases with the number of crossed cells, lights
and scattering events. Empty regions inside a dense grid still require
traversal. With no grids attached, the ordinary shader omits the voxel
walker entirely.

Run the numerical checks on a native GPU with

```sh
cargo test --release --features gpu --test gpu_volume -- --ignored --test-threads=1
```

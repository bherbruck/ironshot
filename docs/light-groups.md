# Relight a CPU or GPU render with light groups

Light groups let you change a lamp's intensity or tint after rendering.
Each group contains the light from its assigned sources, including
reflections, refraction, indirect bounces, volume scattering and caustics.
The native CPU and GPU tracers record these contributions on the same paths
that produce the beauty image. Each path is traced once regardless of the
group count. [Refractive photons](caustics.md) retain the source of each
launch, including emissive meshes, on CPU and GPU.

## Render the three panels of the softbox rig

```sh
cargo run --release --bin ironshot -- --studio softbox --trace 64 --multilayer --lighting-passes --light-group Key=area:0 --light-group Fill=area:1 --light-group Rim=area:2 --output studio.exr
```

This produces RGB channels under `ViewLayer.Combined_Key`,
`ViewLayer.Combined_Fill`, `ViewLayer.Combined_Rim` and
`ViewLayer.Combined_Other`. The last group includes the remaining
illumination and the camera backdrop. The EXR also includes the ordinary
[lighting passes](lighting-passes.md), geometry and Cryptomatte.

To brighten the key by half a stop, multiply its RGB by `sqrt(2)`.
Combine the groups in scene-linear space before display grading.

```text
relit = sqrt(2) * Key + Fill + Rim + Other
```

Equivalently, add `(sqrt(2) - 1) * Key` to the original beauty image.
With unit gains the group sum reconstructs `ViewLayer.Combined` up to
floating-point rounding. The EXR channels already include coverage.
Keep `ViewLayer.Combined.A` unchanged. The ten lighting passes provide
a separate reconstruction by interaction type. Adding both sets would
double the light. See [film compositing](film.md) for animated EXR gains.

## GPU capture and offline viewer

Build with `cargo build --release --locked --features gpu`. With the resulting executable on your path, render and open a standalone mixer.

```sh
ironshot --gpu --trace 128 --bounces 8 --studio strip --width 960 --height 540 --at 19 --multilayer --lighting-passes --light-group Key=area:0 --light-group Rim=area:1 --light-group Top=area:2 --light-group World=environment --matte-samples 16 -o assembly.exr
ironshot relight assembly.exr --mattes -o assembly.html
```

Add `--ray-query` for [native hardware traversal](ray-query.md). Keep denoising and temporal filtering off. To isolate a part, click the render. Choose **Material** and click a ball to include all matching steel balls. [Matte controls and limits](passes.md) apply to both this browser export and the native project.

In a native Rust host, call `let layers = gpu.render_lighting(scene, camera, frame, Some(&config))?;` on a [GpuPathTracer](../src/gpu/trace/capture.rs). Use `None` for interaction passes alone. Both the returned layers and the frame’s linear plane contain 32-bit floats. The capture shader compiles lazily for each traversal, transparency, scattering and dispersion combination. A staging buffer of up to 64 MiB holds one band. Device limits must accommodate the picking plane, source table and at least one band. The whole CPU-side image remains resident for EXR encoding.

[Tests](../tests/light_groups.rs) compare assigned RGB lamps to their analytic values and independently tinted renders. They also check the 32-group limit across row bands, multi-batch transparency, glass dispersion and mesh emission on both traversal paths. The self-contained mixer opens in a browser. Creating the EXR requires a native build.

## Select a light

| CLI source | Rust source | Meaning |
| --- | --- | --- |
| `directional:0` | `LightSource::Directional(0)` | First directional light |
| `punctual:0` | `LightSource::Punctual(0)` | First point or spot light |
| `area:0` | `LightSource::Area(0)` | First analytic rectangle |
| `mesh:42` | `LightSource::Mesh(42)` | Emission from part ID 42, including textures |
| `environment` | `LightSource::Environment` | HDRI, ambient and studio illumination |
| `background` | `LightSource::Background` | Backdrop seen directly by the camera |

Light indices start at zero within each list after the scene and rig have
been configured. Mesh selectors use stable, nonzero instance IDs. The
same material on two parts can therefore belong to different groups.
For a transparent film the background contributes zero. Environment
light still reaches the camera through reflected and transmitted paths.

Repeat a name to combine sources, for example
`--light-group Fill=area:1 --light-group Fill=environment`. Each source
may be assigned once. Names are case-sensitive and may contain 1–64 ASCII
letters, digits, underscores or hyphens. There are up to 31 named groups
plus the reserved `Other` group. Invalid indices and duplicate assignments
are rejected. A hidden or temporarily dark part retains its assignment.

## Use the Rust API

```rust
use ironshot::{Camera, Frame, PathTracer, Scene, glam::Vec3};
use ironshot::trace::passes::{Error, LightGroups, LightSource};

fn relight(scene: &Scene, camera: &Camera, frame: &mut Frame) -> Result<Vec<Vec3>, Error> {
    let mut config = LightGroups::default();
    config.assign("Key", LightSource::Area(0))?;
    let prepared = PathTracer::default().prepare(scene);
    let passes = prepared.render_grouped(camera, frame, None, &config)?;
    // Group order is Other followed by each name in first assignment order.
    Ok((0..passes.pixels().len()).map(|i| {
        let groups = passes.group_pixel(i);
        groups[0] + groups[1] * 2.0_f32.sqrt()
    }).collect())
}
```

The in-memory groups use straight scene-linear RGB. Use
`group_names()` for the names in `group_pixel(i)` order. For shutter taps
and integer supersampling, construct `LightPasses::new_grouped(size, &config)`
and call `accumulate` using the same assignments and weights for each tap.
The accumulator weights by coverage and resolves to straight RGB.
`Multilayer::lighting` applies the final frame alpha during EXR export.

Each group adds 12 bytes per pixel, about 24 MiB at 1920 × 1080. The
default CPU beauty and lighting renderers allocate no group image.
The grouped API works with default features disabled. Native EXR export
uses the `cycles` feature and runs in Rust. The CLI accepts light groups
on raw CPU and GPU multilayer renders. Changing light position, shape or shadow
geometry requires another render. Large gain increases may expose noise
in lights that received few samples in the original render.

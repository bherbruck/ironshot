# CPU and GPU lighting passes

Each native path tracer can save ten additive RGB passes alongside beauty,
geometry and Cryptomatte in one multilayer OpenEXR. It records the light
contributions while tracing the beauty image. Each pass uses the same
camera and lens samples, paths, visibility, CPU adaptive stopping decisions
and multiple importance weights.

## Render an EXR

The example makes a glass and metal study. It prints each pass's mean
linear RGB and the largest difference between beauty and the sum of the
passes.

```sh
cargo run --release --example lighting_passes -- layers.exr 32
```

To use the command line, add `--multilayer --lighting-passes` to a CPU or GPU
render with `--trace N` and an EXR destination. Use raw output without
denoising. For example, render the built-in scene with 32 samples per pixel.

```sh
cargo run --release --bin ironshot -- --trace 32 --multilayer --lighting-passes --output layers.exr
```

To use GPU compute or native ray queries, follow the [GPU capture example](light-groups.md#gpu-capture-and-offline-viewer). Camera rays starting inside homogeneous, fully transmissive scattering glass infer the first medium from a back-facing boundary. A nearer unrelated object can obscure this boundary. For embedded mesh lamps, [the GPU test](../tests/light_groups.rs) compares direct volume energy against the single-scatter integral. Photon maps require CPU rendering. [GPU fibre scattering](gpu-fiber.md) works through the Rust API.

## Reconstruct and edit

Read channels named `ViewLayer.<pass>.R`, `.G` and `.B`. Sum the following
ten passes in scene-linear space to recover `ViewLayer.Combined` RGB up
to floating-point rounding. Copy alpha from `ViewLayer.Combined.A`.

| Direct | Indirect | Contents |
| --- | --- | --- |
| DiffDir | DiffInd | Diffuse reflection, including opaque subsurface transport |
| GlossDir | GlossInd | GGX, anisotropic, metallic, clearcoat and glass reflections |
| TransDir | TransInd | Light transmitted at the first dielectric boundary |
| VolumeDir | VolumeInd | A volume collision as the first camera interaction |
| Emit | | Emission seen directly by the camera |
| Env | | Camera rays that see the background |

These passes already include material color and alpha. A compositor
should use **Add** in linear space without multiplying by `DiffCol` or
alpha again. For example, to soften glossy highlights, multiply
`GlossDir` by 0.7 before adding the remaining passes. Apply the display
transform after recombination. The EXR uses familiar pass names, with
an additive convention that differs from a color-separated Cycles graph.

The first camera interaction selects the pass family. Direct lighting
includes explicit light connections there and rays that reach a light
immediately afterward. Another scattering event or dielectric interface
makes the contribution indirect. A white emitter seen through two
interfaces of a glass sphere therefore contributes to `TransInd`.
An HDR environment seen in a mirror contributes to `GlossDir`.
A fog volume viewed through a refracting shell contributes to the
transmission family. The `Volume` passes apply when the first event
itself is inside the medium.

At a mixed surface each sampled direction contributes to diffuse and
glossy in proportion to the actual per-channel reflection response.
Caustic photons are indirect. An opaque subsurface walk is one outer
diffuse interaction. The final ambient and studio approximation follows
the same direct or indirect classification as the surface it illuminates.
With lighting passes enabled, `Emit` is filtered camera-visible emission.
Without them the geometry exporter retains its center-ray emission sample.

## Rust API

```rust
use ironshot::{Camera, Frame, PathTracer, Scene};
use ironshot::trace::passes::{LightPass, Multilayer, Passes, View};

fn export(scene: &Scene, camera: &Camera, frame: &mut Frame) -> anyhow::Result<()> {
    scene.validate()?;
    let prepared = PathTracer::default().prepare(scene);
    let lighting = prepared.render_lighting(camera, frame, None)?;
    let pixel = lighting.pixels()[0];
    let _diffuse = pixel[LightPass::DiffuseDirect] + pixel[LightPass::DiffuseIndirect];
    let _linear_rgb = pixel.beauty();
    let geometry = Passes::render(
        lighting.size(), View::new(scene, camera), None, None, &[], 8,
    )?;
    let mut output = Multilayer::new(frame, &geometry)?;
    output.lighting(&lighting)?;
    output.write("layers.exr")?;
    Ok(())
}
```

The in-memory passes work with default features disabled. The native EXR
writer uses the `cycles` Cargo feature, enabled by default. It does not
launch Blender. The CPU tracer supports both fixed and adaptive samples.
Pass `Some(AdaptiveSampling::default())` in place of `None` for adaptive
sampling.

For shutter blur or integer supersampling, start with
`LightPasses::new([width, height])`. After each tap's render and holdout,
call `accumulated.accumulate(&tap_passes, &tap_frame, weight)?` using
the same weights as `Exposure`. Accumulation weights each tap by alpha
and resolves to straight RGB in memory. The EXR writer premultiplies
all passes by the final frame alpha exactly once.

Each lighting buffer costs 120 bytes per pixel plus the optional
coverage accumulator. A 1920 × 1080 lighting buffer takes about 237 MiB.
Budget for the frame, geometry, EXR channels and supersampled scratch
buffers separately. Each lighting buffer is limited to 16,777,216 pixels.

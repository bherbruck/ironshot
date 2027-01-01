# Refractive caustics

[Open the projection lens](https://bherbruck.github.io/ironshot/#lens) and let the camera settle. The cyan shape on the ceramic plate comes from light passing through a moving glass element. Turn **Caustics** off under **Camera & light paths**, then restore 65,536 photons to compare. Scrub the six-second clip to see the projection change. WebGPU traces the paused frame. The raster preview and browser CPU fallback do not trace photons.

## Render a frame or a loop

The [lens assembly](../examples/lens.glb) includes a camera, lighting, materials and animation. Use camera 0 so off-camera reflectors stay outside the frame. The [generator](../examples/lens.py) uses the Python standard library. It is optional.

```sh
ironshot examples/lens.glb --clip 0 --gltf-camera 0 --frames 144 --fps 24 --at 0 --width 960 --height 540 --gpu --trace 32 --bounces 8 --caustics 65536 --denoise -o lens.png
ironshot examples/lens.glb --clip 0 --gltf-camera 0 --frames 144 --fps 24 --width 960 --height 540 --gpu --ray-query --trace 16 --bounces 8 --caustics 65536 --denoise -o lens.mp4
```

Drop `--gpu` and `--ray-query` for the native CPU tracer. The video command requires FFmpeg. A directory output saves individual PNGs. The optional [ray query](ray-query.md) backend uses hardware traversal where available. The Cycles bridge uses Blender's own renderer and does not accept these photon settings.

- **Photon count** controls light paths per map. Start with 16,384 for a preview. Increasing camera samples alone cannot remove a mottled photon estimate. The native CLI accepts 1 through 10,000,000 on CPU or 1 through 1,048,576 on GPU.
- **Radius** controls blur in world units. Leave it automatic to scale with transmissive parts and the launch budget. A smaller `--caustic-radius` reveals detail but needs more photons. Oversized kernels can blur thin features and make lookups expensive.
- **Camera bounces** control what the camera sees through glass. A diffuse receiver can show the focused pattern even at zero bounces. Use several bounces to see through the lens itself.

## Film projects

A shot with no photon settings inherits the command line. Set `"caustics": 0` to disable the pass on that shot. A positive count selects automatic sizing unless the same shot includes a positive `caustic_radius`. Here two shots demonstrate the setting on the same asset.

```json
{
  "fps": 24,
  "tracks": [[
    {"input": "lens.glb", "gltf_camera": 0, "start": 0, "end": 48, "caustics": 0},
    {"input": "lens.glb", "gltf_camera": 0, "start": 48, "end": 96, "caustics": 65536}
  ]]
}
```

Save this next to the GLB and render with `ironshot --project film.json --gpu --trace 32 --bounces 8 -o comparison.mp4`. Native film export and portable browser projects preserve the settings. When importing larger CPU counts, the browser keeps the original number for export and limits WebGPU launches to 1,048,576. Use a fixed output size for a fully sampled PNG.

## Embedded rendering

```rust
use ironshot::{gpu::trace::GpuPathTracer, trace::Caustics, Renderer};
let mut renderer = GpuPathTracer::headless(16, 8)?;
renderer.caustics = Some(Caustics::default());
renderer.render_frame(&scene, &camera, &mut frame)?;
let radius = renderer.caustic_radius();
```

Enable the `gpu` Cargo feature. Use `GpuPathTracer::from_device_async` for a shared WebGPU device or `PathTracer::prepare(&scene).with_caustics(options)` for the CPU. The default map budget is 65,536 with up to 12 dielectric events. The pass is off until requested. Use `caustic_launches()` to inspect the prepared GPU budget. Rejected launches and misses still count. The hit count stays on the GPU.

The CPU aims a shared Sobol sequence at transmissive instances. On GPU, a compute pass follows each ray through the scene, applies attenuation and refraction, and deposits flux at the first diffuse receiver. The camera shader looks up neighboring cells in a spatial hash and uses a normalized disk kernel. Instance, normal and distance checks reject unrelated surfaces. A camera move reuses the map. Changes to geometry, materials, lights, media, seed or photon settings regenerate it. [Lighting passes](lighting-passes.md) classify focused light as indirect and [light groups](light-groups.md) retain the original emitter.

## Scope

Directional, point, spot, panel and emissive mesh lights can cast these patterns through closed refractive solids. Internal reflection, absorption, ballistic grid transmission, dispersion and thin-film response can affect the paths. The GPU stack holds up to 32 simultaneous media. Exterior reflections, scattered light and the environment remain camera paths. There is no dedicated reflective photon pass. The finite kernel introduces bias near sharp edges. Atomic insertion order and floating-point traversal can change low bits between runs.

See the [GPU tests](../src/gpu/trace/tests/caustics.rs) for flux through a slab, spectral attenuation, moving focus, shadow rejection, emitter overlap and upstream volume extinction.

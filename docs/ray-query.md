# Native Vulkan ray queries

Enable the `gpu` feature and add `--ray-query` to a GPU path-traced render. The CLI prints whether the selected device uses hardware queries or falls back to the portable compute traversal.

```sh
cargo run --release --locked --features gpu -- --gpu --trace 8 --bounces 4 --ray-query -o bearing.png
```

The default stays on the existing compute BVH. Browsers always use that path. Native ray queries require the Vulkan backend and a device advertising wgpu 30's experimental ray query feature. Set `WGPU_BACKEND=vulkan` to select Vulkan explicitly on a system with multiple backends.

## Embedded rendering

```rust
use ironshot::gpu::{GpuError, trace::GpuPathTracer};

fn viewport() -> Result<GpuPathTracer, GpuError> {
    let tracer = GpuPathTracer::headless_with_ray_query(4, 4)?;
    println!("Vulkan ray queries enabled = {}", tracer.uses_ray_query());
    Ok(tracer)
}
```

Use the regular [frame or texture API](backends.md) after initialization. For a shared native device, call `GpuPathTracer::from_device_with_ray_query(device, queue, samples, bounces)`. The host must enable `EXPERIMENTAL_RAY_QUERY` and request the adapter's acceleration structure limits to use hardware traversal. A device without that capability runs the portable shader. The existing constructors keep portable traversal even on a capable device.

Opting in accepts wgpu's experimental feature risks, including possible soundness bugs. The only unsafe operation in Ironshot's setup is acknowledging that risk when requesting a supported native device. All buffer and acceleration structure operations use checked wgpu APIs. Report suspected wgpu bugs to [gfx-rs/wgpu](https://github.com/gfx-rs/wgpu/issues).

## What changes

The integrator uses ray queries for camera, bounce, picking and visibility rays. Materials, lighting, sampling, progressive accumulation and display are shared. Shadow rays to emissive meshes skip the sampled triangle while still testing intervening geometry.

Each distinct visible mesh gets one bottom-level acceleration structure. Instances share it, including mirrored copies. A top-level structure stores their transforms. Camera changes reuse both levels. Scene edits rebuild the top level and world-space shading data, retaining mesh structures for unchanged assets. The renderer submits acceleration builds on its own queue before the frame commands.

Hardware still needs one shading record per instanced triangle. Each instance's starting triangle offset must fit in 24 bits. Larger offsets, mesh limits and device buffer limits produce a render error. Use the default traversal for scenes beyond the hardware path's limits.

## Reproduce the comparison

```sh
cargo test --release --locked --lib --no-default-features --features gpu gpu::trace::tests::hardware -- --ignored --nocapture --test-threads 1
```

The [test](../src/gpu/trace/tests/hardware.rs) renders 15 instances of one smooth sphere mesh and a ground plane, totaling 547,212 triangles. Materials include steel and refractive glass. Both tracers share a device, render 384 × 216 pixels with eight samples per pixel and four bounces, and read back each frame. The test warms each pipeline, then alternates five independent frames per traversal. Timings exclude initialization and the first geometry build.

Two runs on an RTX 4090 using Vulkan produced the following median frame times for this scene.

| Run | Compute BVH | Ray queries | Speedup |
| --- | ---: | ---: | ---: |
| Hardware tests alone | 35.54 ms | 11.40 ms | 3.12× |
| Full GPU path tracing suite | 39.29 ms | 13.84 ms | 2.84× |

Both runs had a mean absolute RGB difference of 0.0086 on an 8-bit scale. One of 82,944 pixels differed in its object ID, face label or normalized depth beyond a 0.00002 depth tolerance. Edge hits can round differently between traversal methods. Keep the same traversal when comparing frame hashes.

The suite also checks moving and mirrored instances, shared mesh reuse, degenerate triangles, emissive mesh shadows and [nested dispersive glass](dispersion.md). In the prism test, the measured color centroids agreed with numerical integration of Snell's law to within 0.04 pixels on both paths.

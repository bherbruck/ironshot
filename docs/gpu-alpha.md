# GPU material coverage and transparent backgrounds

Use the same material settings in the GPU preview and path tracer. Base-color texture alpha is linear, including when the RGB channels use sRGB. The renderer uses the same filtering, wrapping and UV transform for all four channels.

| Material setting | Visibility |
| --- | --- |
| `AlphaMode::Opaque` | Always covered. This is the default, including when a texture has alpha. |
| `AlphaMode::Mask { cutoff }` | Keep the surface if `opacity × texture_alpha >= cutoff`. |
| `AlphaMode::Blend` | Cover a fraction `opacity × texture_alpha`. |

An absent map contributes alpha 1. Material coverage determines whether a ray reaches a surface. Use `Material::transmission` for refraction through glass.

```rust
use ironshot::{Material, shading::AlphaMode};

let decal = Material {
    alpha_mode: AlphaMode::Mask { cutoff: 0.5 },
    ..Material::default()
};
let ghost = Material {
    opacity: 0.3,
    alpha_mode: AlphaMode::Blend,
    ..Material::steel()
};
```

## Export a transparent image

For a CLI still, add `--transparent` to either GPU render mode.

```sh
ironshot --gpu --transparent -o preview.png
ironshot --gpu --trace 64 --bounces 4 --transparent -o traced.png
```

Enable `transparent` on either GPU renderer. The default is false. Color targets and `Frame::rgba()` contain straight sRGB with linear alpha. The linear attachment stores straight scene-linear color and coverage. In a CPU-readable frame, use `Frame::linear()` for straight RGB and the fourth RGBA byte for coverage. When compositing, multiply linear color by coverage once.

```rust
use ironshot::{Camera, Frame, RenderError, Renderer, Scene, gpu::trace::GpuPathTracer};

fn cutout(scene: &Scene, camera: &Camera, frame: &mut Frame) -> Result<(), RenderError> {
    let mut tracer = GpuPathTracer::headless(64, 4)?;
    tracer.transparent = true;
    frame.enable_linear();
    tracer.render_frame(scene, camera, frame)
}
```

A camera miss returns transparent black. In the path tracer, the backdrop remains available to secondary rays. Pixel coverage is the fraction of camera paths that reached a surface. The renderer divides accumulated radiance by the number of covered paths before grading. Switching this setting or editing a material resets progressive history. Both GPU renderers pick the nearest surface with positive coverage at the pixel center.

## Preview and path tracing

On both native GPUs and WebGPU, opaque and masked geometry share one preview pass. For blended geometry the GPU builds a list of visible fragments at each pixel. An opaque surface blocks fragments at or behind its depth. The preview composites the list front to back in scene-linear light, then grades the result once. Crossing triangles can change order within the same draw. At equal depth the earlier instance wins, then the earlier triangle. The first fragment with positive coverage supplies the picking keys and depth.

The preview uses conservative projected triangle bounds to split the image into tiles that fit the available storage. Each tile reuses up to 64 MiB for fragments (32 bytes each) and about 8 MiB for pixel links. A sparse area can therefore have many layers at a single pixel. The renderer returns `GpuError::Limit` if even one pixel's bounds exceed that budget, if a frame needs more than 4,096 tiles, or if the device provides fewer than five fragment storage bindings. Opaque and masked scenes skip the extra buffers and passes. Very deep stacks cost more because each successive layer requires another scan of that pixel's list.

The GPU path tracer tests coverage during intersection. Rejected hits consume no bounce. Fractional coverage uses a repeatable draw keyed by path, ray, instance and triangle. This applies to camera, bounce and shadow rays. Direct samples of emissive surfaces include their sampled coverage once. Thin geometry may show sampling noise at low sample counts. Portable compute and [native ray queries](ray-query.md) use the same coverage function. The hardware path inspects individual candidate hits in scenes with alpha.

The [GPU integration tests](../tests/gpu_alpha.rs) exercise crossing and mirrored sheets, coplanar ties, a 66-layer stack, tile boundaries, material edits, progressive transparency, blockers and emissive cutouts. Run them on a native adapter.

```sh
cargo test --release --locked --no-default-features --features gpu --test gpu_alpha -- --ignored --nocapture --test-threads 1
```

At 128 samples per pixel, the test's two sheets should contribute approximately 0.251 red and 0.375 green. On an RTX 4090 running Vulkan, both traversal modes measured 0.249 red and 0.374 green. The preview test compares straight color, graded RGBA and picking against the CPU rasterizer.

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

The preview draws opaque and masked geometry first. It sorts blended triangles by camera-space centroid, composites in a half-float linear attachment, then grades the result once. The order is approximate when triangles cross or their depth order changes across the screen. Use the path tracer for these cases. An entirely opaque scene takes the original single render pass.

The GPU path tracer tests coverage during intersection. Rejected hits consume no bounce. Fractional coverage uses a repeatable draw keyed by path, ray, instance and triangle. This applies to camera, bounce and shadow rays. Direct samples of emissive surfaces include their sampled coverage once. Thin geometry may show sampling noise at low sample counts. Portable compute and [native ray queries](ray-query.md) use the same coverage function. The hardware path inspects individual candidate hits in scenes with alpha.

The [GPU integration tests](../tests/gpu_alpha.rs) exercise layered and mirrored sheets, material edits, progressive transparency, blockers and emissive cutouts. Run them on a native adapter.

```sh
cargo test --release --locked --no-default-features --features gpu --test gpu_alpha -- --ignored --nocapture --test-threads 1
```

At 128 samples per pixel, the test's two sheets should contribute approximately 0.251 red and 0.375 green. On an RTX 4090 running Vulkan, both traversal modes measured 0.249 red and 0.374 green. The preview test compares straight color, graded RGBA and picking against the CPU rasterizer.

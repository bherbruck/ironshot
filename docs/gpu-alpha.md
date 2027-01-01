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

## GPU object and material mattes

On native builds, `--gpu --multilayer` computes geometry, motion, `CryptoObject` and `CryptoMaterial` passes on the GPU. Set `--matte-samples` independently of the beauty sample count. The default is eight samples per shutter pose.

```sh
ironshot --gpu --multilayer --matte-samples 16 -o preview.exr
ironshot --gpu --trace 64 --multilayer --matte-samples 32 -o traced.exr
```

Each camera sample follows all visible layers. A sheet with 25% coverage in front of a second sheet with 50% coverage contributes 0.25 to its object matte. The second sheet contributes 0.375. If both use the same material ID, the material matte receives 0.625. The remaining background coverage stays unassigned.

The shader accumulates object and material IDs independently across the shutter. Each pixel keeps the six largest contributions in each category, breaking ties by ascending integer ID. A finish shared by many parts can lead the material ranks even if none of the individual parts makes the object ranks. The EXR writer converts these IDs to Cryptomatte hashes and embeds both manifests.

The Rust API accepts a matching device and queue from either native GPU renderer. Build the material assignments once per shot. Use `MaterialIds::assign` for IDs from a CAD or animation asset library.

```rust
use ironshot::{
    Camera, Scene,
    gpu::{GpuRenderer, mattes},
    trace::passes::{MaterialIds, Passes, View},
};

fn data_passes(
    gpu: &GpuRenderer,
    scene: &Scene,
    camera: &Camera,
    size: [u32; 2],
    ids: &MaterialIds,
) -> Result<Passes, Box<dyn std::error::Error>> {
    let view = View::new(scene, camera);
    let (objects, materials) = mattes::render(
        gpu.device(), gpu.queue(), size, view, &[], 16,
        |part| ids.get(part.id),
    )?;
    let surfaces = mattes::surfaces(
        gpu.device(), gpu.queue(), size, view, None, None,
    )?;
    Ok(Passes::from_surfaces(size, surfaces, objects, materials, ids)?)
}
```

For a static frame, pass `&MaterialIds::from_scene(scene)`. For motion blur, replace the empty exposure slice with up to 16 weighted views. The GPU uses the CPU pass sampler's Sobol sequence, pixel jitter and lens sampling. One spatial sample uses the pinhole center. Visibility runs on the GPU's software BVH even when the beauty pass uses hardware ray queries. Floating-point differences at shared edges and texture cutoffs can change a sample.

The native coverage call blocks for readback. It requires six compute storage buffers per shader stage. Different shutter scenes each need their geometry and base-color maps resident. Camera poses sharing one scene reuse those buffers. The initial histogram has eight entries per category. A pixel needing more entries triggers a retry of the affected span with twice as many entries per pixel. Histogram storage stays within 32 MiB per batch. A pixel that cannot fit returns `GpuError::Limit`.

## Center-ray surfaces and motion

`mattes::surfaces` records the first point with positive coverage on a pinhole ray through each pixel center. This gives stable part and face keys, original triangle indices and barycentric weights even on mirrored geometry. The GPU evaluates texture maps for the surface normal, albedo, emission, roughness and metallic channels. The UV channel retains the mesh coordinates before sampler transforms. Depth is world-space distance along the normalized ray.

To get motion vectors, pass previous and next `View` values to `mattes::surfaces` in place of the two `None` arguments. The GPU finds the same point on each neighboring mesh using the center triangle and weights. The part ID and triangle connectivity must match. Vertices, object transforms, cameras, UVs and alpha maps may change.

Each motion vector points from the center pose to the neighboring pose, in pixels with positive Y down. Check `Surface::valid` to distinguish a stationary point from an unavailable correspondence. A hidden or missing part, a changed topology, zero coverage or a point behind the neighboring camera invalidates that direction. A point outside the frame or occluded by another part can still have valid motion.

The surface pass uses seven compute storage buffers and reads back batches of up to 32 MiB. The center texture atlas and the combined buffer for CAD labels, neighboring mesh streams and neighboring alpha maps must each fit one storage binding. `Passes::from_surfaces` combines the GPU results. `Passes::from_coverage` remains available for CPU center-ray geometry with precomputed coverage.

Run the [matte](../tests/gpu_mattes.rs) and [surface](../tests/gpu_surfaces.rs) tests on a native adapter.

```sh
cargo test --release --locked --no-default-features --features gpu --test gpu_mattes --test gpu_surfaces -- --ignored --test-threads 1
```

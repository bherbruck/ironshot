# Composite a render

Render the built-in bearing or pass a model path to the CLI. A raster, CPU-traced or GPU-traced beauty can share a file with the same CPU-generated surface data.

```sh
ironshot --width 640 --height 360 --at 19 --shutter 3 --multilayer --gpu --trace 32 --studio strip --denoise -o bearing.exr
ironshot --frames 48 --multilayer --exr-sequence --matte-samples 16 -o layers
```

Open the [sample EXR](https://github.com/bherbruck/ironshot/releases/download/passes-preview/ironshot-passes.exr) in Blender's compositor. In a Cryptomatte node, select Image as the source, choose the file and the object layer, then pick a part. The [example matte](https://github.com/bherbruck/ironshot/releases/download/passes-preview/ironshot-matte.png) isolates `Part.1`. These files follow the [Cryptomatte specification](https://github.com/Psyop/Cryptomatte/blob/master/specification/cryptomatte_specification.pdf) for object IDs and embedded manifests.

For a raw CPU trace add `--trace 32 --lighting-passes` to `--multilayer`. The [ten lighting contributions](lighting-passes.md) sum to Combined in linear RGB. This changes Emit to the sampled emission contribution. Keep denoising off when testing the sum.

## Channels

The file contains one flat EXR part. All names below have a `ViewLayer.` prefix.

| Pass | Meaning |
| --- | --- |
| Combined | Scene-linear premultiplied RGBA from the selected renderer |
| Depth, Position, Normal, UV | Distance along a unit camera ray, world position, shading normal and UV coordinates. Misses have depth 1e10 and UV alpha zero |
| DiffCol, Emit, Roughness, Metallic | First-surface albedo, emission and material parameters. These cannot reconstruct per-lobe lighting |
| Vector, VectorValid | Pixel displacements in bottom-left coordinates. XY gives previous minus current, ZW gives current minus next. Validity flags indicate successful projection, including points that may be occluded |
| Part.ID, Face.ID, NDC.Z | Unsigned integer pick IDs and normalized device depth from the beauty frame |
| IndexOB.X | Floating-point part ID at the center of the pixel. Use Part.ID for exact large integers |
| CryptoObject00 through CryptoObject02 | Up to six pairs of hashed part names and coverage weights, ordered by coverage |

Surface data uses the pinhole center ray at the current timestamp. Object coverage samples the pixel, lens and shutter, counting only the first hit. Glass counts as a surface. Reflections and objects behind transparent surfaces receive no additional weight. Use 1–64 matte samples per shutter tap (default 8). The native pass supports up to 16 shutter taps, 8192 pixels per side and 16,777,216 pixels total. Allow several gigabytes of memory for 4K.

## Embed in Rust

With the `cycles` Cargo feature enabled, use a frame rendered with linear output and the matching center pose. Keep IDs and triangle topology stable across poses so barycentric coordinates can track deformation. The Rust vectors both point from the current pixel toward the neighboring pose in top-left coordinates. The writer converts them for EXR.

```rust
use ironshot::trace::passes::{Multilayer, Passes, View};

let center = View::new(&scene, &camera);
let passes = Passes::render([frame.width(), frame.height()], center,
    Some(previous), Some(next), &[], 8)?;
let mut layers = Multilayer::new(&frame, &passes)?;
layers.name(1, "Rotor")?;
layers.value("Wear", |s| s.roughness * s.metallic)?;
layers.color("Tint", |s| s.albedo)?;
layers.write("shot.exr")?;
```

Supply an exposure slice of `(View, weight)` pairs for shutter coverage. An empty slice uses the center pose. Pick unique names and keep them stable across frames.

Use [plates](plates.md) to read a named pass back into an edit. Native pass export operates on single scenes before titles, shadow catching and timeline composition. For Blender-authored view layers, use the [separate .blend host workflow](blend.md).

# Composite a render

Render the built-in bearing or pass a model path to the CLI. A raster, CPU-traced or GPU-traced beauty can share a file with the same CPU-generated surface data.

```sh
ironshot --width 640 --height 360 --at 19 --shutter 3 --multilayer --gpu --trace 32 --studio strip --denoise -o bearing.exr
ironshot --frames 48 --multilayer --exr-sequence --matte-samples 16 -o layers
```

Open the [sample EXR](https://github.com/bherbruck/ironshot/releases/download/passes-preview/ironshot-passes.exr) in Blender's compositor. In a Cryptomatte node, select Image as the source, choose the file and the object layer, then pick a part. The [example matte](https://github.com/bherbruck/ironshot/releases/download/passes-preview/ironshot-matte.png) isolates `Part.1`. These files follow the [Cryptomatte specification](https://github.com/Psyop/Cryptomatte/blob/master/specification/cryptomatte_specification.pdf) for object IDs and embedded manifests.

For a raw native CPU or GPU trace add `--trace 32 --lighting-passes` to `--multilayer`. The [ten lighting contributions](lighting-passes.md) sum to Combined in linear RGB. This changes Emit to the sampled emission contribution. Keep denoising off when testing the sum.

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
| CryptoMaterial00 through CryptoMaterial02 | The six largest finishes, merged independently before dropping any low-ranked objects |
| IndexMA.X, Material.ID | Center-ray material ID as a float and exact unsigned integer |

Surface data uses the pinhole center ray at the current timestamp. Object and material coverage sample the pixel, lens and shutter. Alpha-blended surfaces contribute opacity times the remaining transmittance, leaving the remainder to deeper geometry. Opaque refractive glass counts as a surface. Reflections have no coverage of their own. Native GPU renders use [compute visibility](gpu-alpha.md) for ranked pairs, center-ray surfaces and motion vectors. Embedded hosts can combine independent readbacks with `Passes::from_surfaces`. The writer validates lengths, finite samples and IDs before encoding. Use 1–64 matte samples per shutter tap (default 8). The native pass supports up to 16 shutter taps, 8192 pixels per side and 16,777,216 pixels total. Allow several gigabytes of memory for 4K.

## Select a part or finish

CLI multilayer renders assign `Part.N` and `Material.N` names. The default material ID is the smallest part ID in the group with equal material parameters and matching samplers of shared images. The CLI assigns them before animation. Hidden parts stay in the manifest so a sequence can use one selection across frames. A material imported as two separately allocated textures may receive two IDs.

Use `ironshot relight assembly.exr --mattes -o assembly.html` on a [grouped render](light-groups.md). The optional picker stores up to 65,535 names per category, with one coverage byte per rank. Pick by object or material, click a pixel for its largest contributor, or select any name from the menu. Choose **Whole image** to clear. **Show original** temporarily bypasses the selection and all lamp changes.

**Save film JSON** includes the current selection. Use the same field on a still or a numbered EXR plate in a native film.

```json
{"tracks":[[{"plate":"assembly.exr","start":0,"end":48,
  "matte":{"material":"Material.1"},"relight":{"Rim":1.4}}]]}
```

For a single part use `"matte":{"object":"Part.1"}`. The native reader takes the original 32-bit weights from all six ranks in a single-part Ironshot EXR. It applies the selected coverage to the straight color before resampling and compositing. This isolates the already blended pixel color. Separate renders are needed to recover the colors behind an occluder or disentangle two surfaces in the same pixel. The plate must use Combined, with no `exr_pass` override.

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

For both kinds of mattes create `let mut ids = MaterialIds::from_scene(&scene);` from `ironshot::trace::passes`. Set explicit IDs with `ids.assign(part, material)?`. Call `Passes::render_with_materials` with those same arguments and a final `&ids`. Use `layers.material_name(material, "Anodized")?` before writing. The [native CLI](../src/capture.rs) also shows how to attach GPU coverage. The original `Passes::render` retains its object-only output.

Supply an exposure slice of `(View, weight)` pairs for shutter coverage. An empty slice uses the center pose. Pick unique names and keep them stable across frames.

Use [plates](plates.md) to read a named pass back into an edit. Native pass export operates on single scenes before titles, shadow catching and timeline composition. For Blender-authored view layers, use the [separate .blend host workflow](blend.md).

# Scene-linear compositing

`ironshot --composite plan.json` processes each output frame before display effects. The CLI enables the linear buffer automatically. The [optics example](../examples/composite_graph.rs) builds a graph in Rust and renders a copper assembly with a luminous rim, a shadow and an animated calibration dial.

```sh
cargo run --release --example composite_graph -- optics.png
```

## JSON graph

Save this as `plan.json`. It cuts the visible geometry away from the backdrop, puts a cyan border behind it, adds a shadow, and composites the result over a new gradient.

```json
{
  "nodes": [
    {"id":"bg", "op":"gradient", "start":[0,0], "end":[0,720], "from":[0.03,0.12,0.18], "to":[0.002,0.006,0.018]},
    {"id":"empty", "op":"object", "object":0},
    {"id":"subject", "op":"invert", "src":"empty"},
    {"id":"cutout", "op":"mask", "src":"input", "mask":"subject"},
    {"id":"outer", "op":"expand", "src":"subject", "radius":4},
    {"id":"outline", "op":"subtract", "src":"outer", "other":"subject"},
    {"id":"soft", "op":"blur", "src":"outline", "sigma":1.2},
    {"id":"rim", "op":"paint", "src":"soft", "color":[0.06,1.2,2.6]},
    {"id":"bordered", "op":"over", "src":"cutout", "background":"rim"},
    {"id":"shadow", "op":"shadow", "src":"bordered", "offset":[0,12], "sigma":10, "color":[0,0,0], "opacity":0.68},
    {"id":"merged", "op":"over", "src":"shadow", "background":"bg"},
    {"id":"final", "op":"glow", "src":"merged", "threshold":1.0, "sigma":9, "intensity":0.4}
  ],
  "output":"final"
}
```

Each `id` must be unique. The reserved image `input` is the current render. References point to earlier nodes, and the final `output` must be an image. A graph can contain up to 512 declared nodes and 256 levels of dependencies. Shared dependencies run once per frame. Buffers can be reused after their last consumer.

Colors are linear RGB triples. Values above one are valid. Coordinates are in pixels from the upper-left corner. Masks represent coverage from zero to one. Inspect a mask with `grayscale`.

### Sources

| Operation | Fields | Result |
| --- | --- | --- |
| `solid` | `color`, optional `alpha` (default 1) | Image |
| `gradient` | `start`, `end` points and `from`, `to` colors | Opaque image |
| `still` | `path` relative to the JSON file | Full-resolution PNG, JPEG or Radiance HDR plate |
| `object` | `object` picking ID and optional `face` label | Primary frame mask, ID 0 selects background |
| `depth` | `near`, `far` in projected NDC depth | Far mask, ignoring empty pixels |
| `circle` | `center`, `radius` | Antialiased mask |
| `rectangle` | `origin`, `size` | Antialiased mask |

Stills must match the rendered dimensions. PNG and JPEG color channels are decoded from sRGB. Radiance HDR values are linear.

### Operations

Every operation below takes a `src` reference. Images are composited in floating-point premultiplied form. Color correction and keying operate on straight color. The frame stores straight RGB and 8-bit coverage after the final graph write.

| Operation | Input and controls |
| --- | --- |
| `alpha` | Image to mask |
| `luma` | Image to smooth Rec. 709 mask between `low` and `high`, multiplied by alpha |
| `invert` | Complement of a mask |
| `intersect`, `union`, `subtract` | Combine mask with `other` mask |
| `expand` | Square mask dilation by integer `radius`. Negative erodes |
| `paint`, `grayscale` | Apply a mask as the alpha of `color`, or display the mask as gray |
| `mask` | Multiply image coverage by `mask` |
| `mix` | Crossfade two images. White `mask` selects `other` |
| `over` | Foreground image over `background`. Optional `mode` is `normal`, `add`, `multiply`, `screen`, `overlay`, `darken`, `lighten` or `difference` |
| `opacity` | Multiply image alpha by `value` |
| `grade` | Optional exposure `stops`, RGB `lift`, `gamma`, `gain`, `contrast` about `pivot` (default 0.18) and `saturation` |
| `key` | Linear screen `color`. Optional `tolerance` (0.08), `feather` (0.2), `spill` (0.75) and `strength` (1) |
| `blur` | Image or mask, Gaussian `sigma` in pixels, 0 to 512 |
| `directional_blur` | Image, full shutter `displacement` vector and `samples` (1 to 256) |
| `glow` | Image. Optional `threshold`, soft `knee`, `sigma`, `intensity`, and RGB `tint` |
| `shadow` | Image over its own shadow, using `offset`, `sigma`, `color` and `opacity` |
| `transform` | Image or mask. Optional `pivot`, `scale`, clockwise `rotation` in radians and `translation` |

The key compares normalized RGB proportions. Dim and bright patches of the same hue share a key. Below a total linear intensity of 1/255 the chromaticity fades to neutral. The spill control removes screen hue while preserving luminance. Follow the key with `alpha` and `grayscale` to inspect the matte.

Blur uses a sampled Gaussian through six pixels of standard deviation. Wider kernels use three running box filters matched to the requested variance. Blur extends edge pixels. Transforms and directional blur sample transparent black outside the fixed canvas.

### Keyframes

Opacity, translation, rotation and scale accept constants or arrays of `[seconds, value]` keys. Keys interpolate linearly and hold at the ends. Scale and translation are two-component vectors. A scale of zero collapses the layer to transparent.

```json
{
  "nodes": [
    {"id":"plate", "op":"still", "path":"foreground.png"},
    {"id":"keyed", "op":"key", "src":"plate", "color":[0,1,0]},
    {"id":"move", "op":"transform", "src":"keyed", "translation":[[0,[-80,0]],[1,[0,0]]]},
    {"id":"fade", "op":"opacity", "src":"move", "value":[[0,0],[0.5,1]]},
    {"id":"final", "op":"over", "src":"fade", "background":"input"}
  ],
  "output":"final"
}
```

## Rust API

Enable the `graphics` feature, included by the default CLI build. Compile once per topology. Render into a fresh or fully redrawn frame for each timestamp.

```rust
use ironshot::{Frame, Lighting, compositor::graph::{Image, Keyer}};
use std::time::Duration;

let mut frame = Frame::new(1280, 720)?;
frame.enable_linear();
// Render the primary scene here.
let foreground = Image::plate(0).key(Keyer::default());
let background = Image::input().blur(3.);
let graph = foreground.over(&background).compile()?;
let mut plate = Frame::new(1280, 720)?;
plate.enable_linear();
// Render the second view here.
graph.apply_with(&mut frame, &[&plate], &Lighting::default(), Duration::ZERO)?;
```

Use `apply` for a single primary frame. `render` returns a floating-point `LinearImage` without display conversion or alpha quantization. `Image::still` accepts one of these images. `Image::layers` and `Mask::matte` integrate the existing path and text APIs. The primary frame retains its original depth and picking buffers even when a transform moves color pixels. Sample object masks before moving them.

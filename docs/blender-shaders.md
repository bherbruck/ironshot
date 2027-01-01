# Blender materials in Rust

[Edit Patina in the browser](https://bherbruck.github.io/ironshot/#patina) · [Compare the finished frame](https://bherbruck.github.io/ironshot/compare/#patina/query) · [Animated GLB](../examples/patina.glb) · [Shader JSON](../examples/patina.json)

![Patina control rendered with hardware ray queries](compare/patina-query.png)

Open **Studio → Material nodes**. Choose a color stop on the enamel ramp, edit its sRGB value, then **Apply**. Select the Noise node to adjust scale or detail. **Download GLB** keeps the edited graph, geometry and animation together. **Undo apply** restores the last edit. A material override can hide the graph, so choose **As modeled** to inspect it.

Ironshot evaluates the linked inputs in Rust. A GLB import samples the graph on the CPU once per material, shares the maps between instances, and uses them for native CPU, GPU and browser rendering. The browser runs this code as WebAssembly. The imported clip can animate while these textures stay fixed. Changing a node reloads the model and bakes its maps again.

## Export from Blender

For a trusted Blender project with a Principled BSDF connected to Material Output, connect the active UVs to your procedural nodes. Run the [exporter](../scripts/export_shader.py) with Blender 4.2. Use one or more `--material` names to limit conversion. Other materials keep Blender's standard glTF representation.

```sh
blender -b --disable-autoexec product.blend --python-exit-code 1 --python scripts/export_shader.py -- --material Paint --size 512 --output product.glb --graph paint.json
ironshot product.glb --gltf-camera 0 -o preview.png
ironshot shader product.glb --material Paint --uv 0.3 0.7
ironshot shader paint.json --channel color -o color.exr
```

A GLB is self-contained. Blender is needed to read the original .blend, and other glTF viewers may only show the fallback material. Blender's exporter omits area lights. Material parameters are taken at the current frame. The supplied study uses Blender's active actions for the animated model and camera.

## Author and sample a graph

A material carries a versioned object under `extras.ironshot_shader`. The same object can be saved on its own. A socket holds a number, a linear RGB or RGBA array, or a zero-based link to a previous node. For example, this graph uses the horizontal UV coordinate for roughness and remaps it into two enamel colors.

```json
{
  "version": 1, "size": [256, 256],
  "nodes": [
    {"op": "uv"},
    {"op": "separate", "value": {"node": 0}, "channel": 0},
    {"op": "mix", "mode": "MIX", "factor": {"node": 1},
     "a": [0.01, 0.05, 0.11], "b": [0.1, 0.6, 0.55]}
  ],
  "outputs": {"base_color": {"node": 2}, "metallic": 0.4, "roughness": {"node": 1}}
}
```

With the Rust `import` feature, use [Graph](../src/shader.rs) independently of file import or rendering.

```rust
use ironshot::{glam::Vec2, shader::Graph};

let doc = serde_json::from_str(include_str!("../examples/patina.json"))?;
let graph = Graph::from_json(&doc)?;
let point = graph.sample(Vec2::new(0.25, 0.75))?;
let (material, textures) = graph.bake()?;
```

The direct sampler works in Blender UV space, V increasing upward. Texture rows start at the top and baked maps follow glTF UV conventions. Color and emission use sRGB encoding in the textures, with separate peak emission factors for HDR. Packed roughness, metallic and transmission maps use linear values. The CLI can save color, alpha, metallic, roughness, transmission, emission and bump height. EXR preserves linear values. PNG applies a display transfer curve.

Supported operations include scalar and vector math, mapping, 3D fBM noise, gradients, checker, color ramps, mix, hue and saturation, separate and combine, luminance, map range, PNG and JPEG image sampling, tangent normal maps and height bump. The [decoder](../src/shader/parse.rs) defines socket names, enum values and defaults. Bump distances assume a unit UV square. Bump and normal maps are terminal nodes. Coat, IOR and anisotropy controls are constants. Arbitrary shader closures, generated 3D coordinates, per-hit ray inputs, animated shader sockets and direct .blend loading in the browser remain open.

Each program is bounded to 512 nodes, 2048 pixels per axis and 4,194,304 embedded image pixels. The importer also limits total shader texels, estimated work and texture memory. Unsupported links or malformed programs fail validation.

## Reproduce the comparisons

Recreate the [study](../examples/shader_study.py) and graph with Blender. The two Rust commands below evaluate the graph at all 262,144 texel centers before material map quantization.

```sh
blender -b --factory-startup --python-exit-code 1 --python examples/shader_study.py -- --output study.blend
blender -b --disable-autoexec study.blend --python-exit-code 1 --python scripts/export_shader.py -- --material Patina --size 512 --output study.glb --graph study.json
ironshot shader study.glb --material Patina --channel color -o iron-color.exr
ironshot shader study.glb --material Patina --channel roughness -o iron-roughness.exr
blender -b --disable-autoexec study.blend --python-exit-code 1 --python scripts/check_shader.py -- --material Patina --size 512 --output .
```

The [reference script](../scripts/check_shader.py) routes each original Blender input through emission on an orthographic UV plane. Blender 4.2 Cycles CPU and Ironshot produced the following absolute differences in linear RGB, with one sample per texel.

| Input | Mean | RMS | Peak |
| --- | ---: | ---: | ---: |
| Base color | 0.000000997 | 0.00000685 | 0.000567 |
| Roughness | 0.000000350 | 0.000000489 | 0.00000405 |

A separate lighting comparison uses the same Rust-baked textures and camera in both renderers. At frame zero the mean absolute RGB error against Cycles was 1.365 out of 255 for GPU compute and 1.359 for hardware ray queries. Both peaked at 121 near the bevel. The tests used a Windows RTX 4090, Vulkan, Blender 4.2 OptiX and denoising. These results cover this material and shot only.

```sh
ironshot examples/patina.glb --clip 0 --gltf-camera 0 --frames 144 --at 0 --width 960 --height 540 --gpu --trace 128 --bounces 5 --denoise --studio strip --cycles -o cycles.png
ironshot examples/patina.glb --clip 0 --gltf-camera 0 --frames 144 --at 0 --width 960 --height 540 --gpu --trace 128 --bounces 5 --denoise --studio strip --ray-query -o query.png
ironshot measure query.png cycles.png
```

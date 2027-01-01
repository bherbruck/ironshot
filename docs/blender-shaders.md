# Blender materials in Rust

[Edit Patina in the browser](https://bherbruck.github.io/ironshot/#patina) · [Compare the finished frame](https://bherbruck.github.io/ironshot/compare/#patina/query) · [Animated GLB](../examples/patina.glb) · [Shader JSON](../examples/patina.json)

![Patina control rendered with hardware ray queries](compare/patina-query.png)

Open **Studio → Material nodes**. Choose a color stop on the enamel ramp, edit its sRGB value, then **Apply**. Select the Noise node to adjust scale or detail. **Download GLB** keeps the edited graph, geometry and animation together. **Undo apply** restores the last edit. A material override can hide the graph, so choose **As modeled** to inspect it.

Ironshot evaluates the linked inputs in Rust. The CPU bakes each static graph once. Animated materials bake at the requested clip time and reuse the last pose across instances. Native CPU, GPU and browser renderers use the same maps. The browser runs the bake as WebAssembly. For interactive work, try a 128 or 256 pixel map first.

## Export from Blender

For a trusted Blender project with a Principled BSDF connected to Material Output, connect the active UVs to your procedural nodes. Run the [exporter](../scripts/export_shader.py) with Blender 4.2. Use one or more `--material` names to limit conversion. Other materials keep Blender's standard glTF representation.

```sh
blender -b --disable-autoexec product.blend --python-exit-code 1 --python scripts/export_shader.py -- --material Paint --size 512 --output product.glb --graph paint.json
ironshot product.glb --gltf-camera 0 -o preview.png
ironshot shader product.glb --material Paint --uv 0.3 0.7
ironshot shader paint.json --channel color -o color.exr
```

A GLB is self-contained. Blender is needed to read the original .blend, and other glTF viewers may only show the fallback material. Blender's exporter omits area lights. Material parameters use the current frame by default. Add `--animate` to follow changes across the scene frame range. The supplied study uses Blender's active actions for the animated model and camera.

## Animate material inputs

![Flux enamel shifting from teal through blue, violet, red, ochre and jade over the six-second clip](compare/flux.png)

Open [Flux](https://bherbruck.github.io/ironshot/#flux), pause at three seconds and open **Studio → Material nodes**. Select **Mapping** and expand **Keyframes**. Choose **Location**, edit X, then **Apply**. Return to zero to see the untouched first pose. The same controls let you create a track on an unkeyed socket with **Add key**, change interpolation and remove a key. Use **Download GLB** to take the motion with you. A model without a glTF animation gets a material-only clip when you add its first key.

The [Flux GLB](../examples/flux.glb) and [standalone graph](../examples/flux.json) animate the mapping origin and seven enamel ramp stops. Blender evaluates the node tree at each source frame and at optional subdivisions. The exporter writes seconds from the scene start, accounting for the source frame rate and its base. One sample per frame is the default. Use `--substeps 2` for half frames or up to 16 for faster changes. Only material inputs gain these extra samples. The mesh uses the glTF exporter's own transform sampling.

```sh
blender -b --factory-startup --python-exit-code 1 --python examples/shader_study.py -- --animate --output flux.blend
blender -b --disable-autoexec flux.blend --python-exit-code 1 --python scripts/export_shader.py -- --animate --substeps 2 --material Patina --size 256 --output flux.glb --graph flux.json
ironshot shader flux.json --time 3 --uv 0.25 0.75
ironshot flux.glb --clip 0 --gltf-camera 0 --frames 144 --fps 24 --width 960 --height 540 --gpu --ray-query --trace 64 --denoise --bounces 5 --shutter 2 --studio strip -o flux.mp4
```

The graph's optional `animation` object targets one zero-based clip. This example animates an existing numeric roughness input.

```json
{
  "version": 1, "size": [16, 16], "nodes": [],
  "outputs": {"roughness": 0.2},
  "animation": {"clip": 0, "duration": 2, "tracks": [
    {"path": "outputs.roughness", "interpolation": "LINEAR",
     "keys": [[0, 0.2], [1, 0.8], [2, 0.2]]}
  ]}
}
```

Use `nodes.1.location` for a whole vector, `nodes.1.location.0` for X, or `nodes.4.stops.0` for a full ramp stop. The key value has the same shape as the target. Times increase strictly within the clip. `STEP` holds the left key and `LINEAR` interpolates component by component. Values hold beyond the outer keys. The importer rejects overlapping paths and limits a graph to 4,096 tracks and 262,144 keys. Topology, links and image sources stay fixed. Animated UV maps that require a separate atlas for each triangle are unsupported. The transform-only `--bake-motion` exporter requires static materials.

For standalone Rust use `graph.animation()` to get the clip and duration, then `graph.at(seconds)?.sample(uv)?` or `graph.at(seconds)?.bake()?`. For scene playback use `Motion::try_pose` or `GltfScene::try_pose`. A bounds or transform query can call `Motion::try_pose_geometry` to skip material baking. Disable an overridden part with `motion.set_material_enabled(id, false)` and re-enable it before seeking to restore the source material.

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

Supported operations include scalar and vector math, mapping, 3D fBM noise, gradients, checker, color ramps, mix, hue and saturation, separate and combine, luminance, map range, PNG and JPEG image sampling, tangent normal maps and height bump. The [decoder](../src/shader/parse.rs) defines socket names, enum values and defaults. Bump distances assume a unit UV square. Bump and normal maps are terminal nodes. Coat, IOR and anisotropy accept numeric parameters, including keyframes. Arbitrary shader closures, generated 3D coordinates, per-hit ray inputs and direct .blend loading in the browser remain open.

Each program is bounded to 512 nodes, 2048 pixels per axis and 4,194,304 embedded image pixels. The importer also limits total shader texels, estimated work and texture memory. Unsupported links or malformed programs fail validation.

## Check animated frames against Cycles

To inspect the original Blender shader at a fractional frame, use the same texel centers in both tools. The study starts at frame 0 at 24 fps.

```sh
ironshot shader flux.glb --time 1.97916667 --channel color -o iron-color.exr
ironshot shader flux.glb --time 1.97916667 --channel roughness -o iron-roughness.exr
blender -b --disable-autoexec flux.blend --python-exit-code 1 --python scripts/check_shader.py -- --material Patina --frame 47.5 --size 256 --output .
```

The [checker](../scripts/check_shader.py) writes linear EXRs and `comparison.json`. Across frames 0, 24, 47.5, 48, 72, 96, 120 and 144, the worst frame means were 0.00000189 for base color and 0.000000375 for roughness. The largest individual color difference was 0.0005444. At 47.5, one sample per frame gave 0.000279 mean color error. Two samples reduced that to 0.00000162. Linear interpolation between exported keys remains an approximation to the original F-curves.

At frame 72 with identical baked maps, the 960 × 540 lit render differed from Cycles OptiX by 1.448 RGB levels out of 255 for GPU compute and 1.442 for hardware ray queries. Peak error was 121 at (683, 176). This uses the 128-sample denoised settings below with `examples/flux.glb` and `--at 72`. A [Playwright check](../web/tests/shader-motion.mjs) compares paused frames with held keys, seeks backward, edits one key and reopens the GLB. It exercises WebGPU and CPU separately.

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

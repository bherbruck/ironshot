# Comparing Ironshot and Blender Cycles

[Drag the comparison slider](https://bherbruck.github.io/ironshot/compare/) to inspect the bearing, machined dial and glass dial. The PNGs are stored in [compare](compare). The left side is the independent Rust and WGSL renderer. The right side is Blender 4.2.0 running Cycles on OptiX. Both used the same RTX 4090.

## Render with Cycles

Install Blender separately on the rendering machine. Put `blender` on PATH or point `IRONSHOT_BLENDER` to its absolute executable path. The Windows preview ZIP and the default Cargo CLI build include the bridge. The browser and the standard Docker image have no Blender installation.

```powershell
$env:IRONSHOT_BLENDER = "C:\Program Files\Blender Foundation\Blender 4.2\blender.exe"
.\ironshot.exe --cycles --gpu --denoise --studio strip --trace 128 --at 19 -o bearing.png
.\ironshot.exe --studio strip --at 19 -o bearing.blend
.\ironshot.exe --at 19 -o bearing.glb
```

Use `--cycles` alone for CPU rendering, or add `--gpu` for the first supported compute backend. On the test machine this selected OptiX. A requested GPU that is unavailable returns an error. Cycles defaults to 64 samples and eight bounces. `--adaptive` enables adaptive sampling and `--denoise` selects Open Image Denoise. Cycles can render a single still or every pose in a sequence.

For a Rust host enable the `cycles` feature, construct [Cycles](../src/cycles.rs) with the desired settings and call `Renderer::render_frame`. The renderer keeps a Blender process open across successive calls. The bridge starts Blender with factory settings and automatic script execution disabled. Each call transfers the current visible geometry and PBR textures via GLB, plus camera, lighting and material properties. Blender reconstructs the shot and returns a linear RGBA EXR. Ironshot applies the output grade and uses its own rasterizer for picking keys and projected depth. A camera move still incurs scene transfer and import costs. Use the native preview backend for interaction.

The GLB and BLEND exports default to a single pose. The packed BLEND includes the camera, materials, lights and baked environment. The GLB contains geometry, surface data and source identifiers. To render an existing Blender scene with its own graph, use [native Blender input](blend.md). Differences in tangent orientation, light sampling, lens limits, scattering and color transforms can change the output. Saving directly from Blender uses its own display transform.

## Shadow caustics

Use `--shadow-caustics` to enable manifold next event estimation in Cycles. The switch works with `--cycles`, including project renders, and with static or animated Blender exports.

```sh
ironshot examples/lens.glb --clip 0 --gltf-camera 0 --at 0 --frames 144 \
    --cycles --shadow-caustics --gpu --trace 64 --bounces 8 --denoise -o lens.exr
ironshot examples/lens.glb --gltf-camera 0 --shadow-caustics -o lens.blend
```

Rust callers can set `cycles::Settings::shadow_caustics`. It defaults to false. For an imported scene the bridge marks parts with positive material transmission as casters and the other parts as receivers. It enables each Blender sun, point, spot and area lamp. HDR lighting and emissive meshes, including sheared area panels exported as geometry, have no lamp switch. For authored Blender inputs edit the flags in Blender. Ironshot leaves them intact.

The [projection lens](compare/lens.md) demonstrates two Blender 4.2 limitations. The focused pattern with Shadow Caustics barely responds to changes in volume absorption. With the exported zero-angle sun it is also much fainter on CPU than on OptiX. To experiment on CPU, open the exported scene in Blender and set the Sun angle to 0.53° (0.0092 radians). This broadens shadows. The exporter preserves the original directional light by default.

The independent CPU and GPU renderers use [photon mapping](caustics.md) with `--caustics COUNT`. Choose one method per render.

## Export animation

Use `--bake-motion` to include object keyframes. The interactive viewer plays the first GLB animation. The packed Blender project includes an editable timeline and a fixed camera.

```sh
ironshot --bake-motion --frames 96 --fps 24 -o bearing.glb
ironshot --bake-motion --frames 96 --fps 24 --studio strip --trace 128 --denoise -o bearing.blend
ironshot assembly.glb --clip 0 --bake-motion --frames 180 --fps 30 -o assembly.blend
```

[TransformClip](../src/export/clip.rs) stores one translation, quaternion and scale per object per frame, including an end key at the loop boundary. It shares geometry across poses. The CLI supports the built-in bearing and rigid glTF clips with a fixed set of objects. Deforming meshes, shear, visibility changes and live rigs cannot be baked to these transform tracks. Use rendered frames for those animations. The CLI caps the total at eight million part poses.

## Reproduce the comparison

Build the GPU CLI with `cargo build --locked --release --features gpu`. Run the commands with `target/release` on PATH. Repeat the three render commands with `--cycles` and a different output name for the reference set.

```sh
cargo run --locked --release --example material_graph -- dial.glb
ironshot --gpu --trace 128 --bounces 8 --denoise --studio strip --at 19 --width 1280 --height 720 -o bearing-native.png
ironshot dial.glb --gpu --trace 128 --bounces 8 --denoise --studio softbox --width 1280 --height 720 --zoom 1.57 --pitch 19 -o dial-native.png
ironshot dial.glb --gpu --trace 128 --bounces 8 --denoise --studio softbox --width 1280 --height 720 --zoom 1.57 --pitch 19 --material glass --ground -o glass-native.png
```

The bearing exposes the metallic blend and silhouette edges. The dial tests baked relief. The glass highlights remaining differences in transmitted light, reflections, noise and contact shadows. Both backends use their usual denoisers and the same final Ironshot display transform. These examples compare the finished images. They do not isolate the integrators or measure production readiness across other scenes.

For the bearing, a local build before the metallic and film-filter corrections had a mean absolute error of 8.59 channel values against the Cycles reference. The revised image measured 2.97. The calculation uses 8-bit display RGB, masking out pixels where all three reference channels are within eight levels of the top-left background. The figures apply only to this shot. Use the following code with NumPy and Pillow to check the current pair from the repository root.

```python
from PIL import Image
import numpy as np

def rgb(name):
    return np.asarray(Image.open("docs/compare/bearing-" + name + ".png").convert("RGB"), dtype=float)

reference = rgb("cycles")
subject = np.abs(reference - reference[0, 0]).max(axis=2) > 8
print(np.abs(rgb("native") - reference)[subject].mean())
```

For glass, full-image mean absolute RGB error fell from 4.31 in the [film preview](https://github.com/bherbruck/ironshot/tree/c57a676f95841f80eff95e59c6ef70d99822317d/docs/compare) to 1.54 at identical settings. Average absolute channel differences over the whole glass image without masking. The corresponding full-image values for the bearing and dial are 0.78 and 2.13. These are measurements of three specific renders.

The GPU tracer broadens glossy lobes after earlier scattering and samples area lights and HDR lighting through rough glass exits. Like Cycles’ default glossy filtering, this reduces noise and can soften indirect caustics. Use `--glossy-filter 0` with `--gpu --trace N` to keep the sharp paths. The default strength is 1. Set `GpuPathTracer::glossy_filter` when embedding. The reference renders remain unchanged.

## Additional Rust tools

- [Material graphs](../src/nodes.rs) bake procedural color, roughness, metallic, emission, transmission and normal maps for the texture-capable renderers. The [dial example](../examples/material_graph.rs) combines radial ramps, noise, rings, Voronoi cells and bump mapping.
- [Rigid bodies](../src/rigid.rs) bind scene parts to moving boxes and spheres. Use release times and impulses for staged disassembly. For convex parts, [generate capped fragments](../examples/fracture.rs) and bind them to sphere proxies. Fast motion may require more simulation steps.
- [Liquid simulation](../src/fluid.rs) provides emitters, obstacles and surface meshing for short pours. For pressure projection, see the [particle and grid solver](liquid.md).
- [Animated import](../src/import/motion.rs) applies morph targets before skinning. Use `Motion::try_pose` to handle invalid poses explicitly. Geometry and animation data have a 128 MiB allocation budget on WebAssembly and 512 MiB natively.

## Two triangular lights

[Compare the CPU, GPU and Cycles renders](https://bherbruck.github.io/ironshot/compare/#mesh) of a steel sphere and matte floor. All three use the same Rust scene, two bounces, 128 samples and denoising. The only lights are two emissive triangles. The reference uses Blender 4.2 on OptiX. The Rust paths use the spatial filter and Cycles uses Open Image Denoise. The [GPU sampling test](gpu-lights.md) separately checks convergence without denoising.

```sh
cargo run --locked --release --features gpu --example mesh_light -- mesh-native.ppm 128 gpu 4
cargo run --locked --release --features gpu --example mesh_light -- mesh-cpu.ppm 128 cpu 4
cargo run --locked --release --features gpu --example mesh_light -- mesh-cycles.ppm 128 cycles 4
ffmpeg -i mesh-native.ppm mesh-native.png
ffmpeg -i mesh-cpu.ppm mesh-cpu.png
ffmpeg -i mesh-cycles.ppm mesh-cycles.png
ironshot measure mesh-native.png mesh-cycles.png
ironshot measure mesh-cpu.png mesh-cycles.png
```

| Ironshot renderer | RGB mean absolute error | RGB RMS error | Largest channel error | Block SSIM |
| --- | ---: | ---: | ---: | ---: |
| RTX 4090 Vulkan | 1.099 | 2.465 | 133 | 0.9964 |
| CPU | 1.256 | 2.907 | 204 | 0.9866 |

These comparisons include the dark background. Near the triangle edges and around reflected highlights, individual pixels differ substantially. [Definitions](verification.md)

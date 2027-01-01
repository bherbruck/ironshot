# From a STEP assembly to a matched Cycles frame

[Play the assembly in the browser](https://bherbruck.github.io/ironshot/#coupling) or [inspect frame 26 side by side](https://bherbruck.github.io/ironshot/compare/#coupling/query). The viewer starts paused. Press Space to play. Use **Difference ×8** in the comparison to inspect specular highlights.

![F6 flexible coupling](coupling-query.png)

## What matches

The same [animated GLB](../../examples/coupling.glb) drives the camera and all 15 parts. Both renderers use the strip studio at 1280 × 720 with 128 samples per pixel, eight bounces and their respective denoisers. The reference uses Blender 4.2 with Cycles on OptiX. The Rust paths use Vulkan on the same RTX 4090.

| Image vs [Cycles](coupling-cycles.png) | Full-frame mean absolute RGB error | Center crop | Full-frame RMS | Peak | Block SSIM |
| --- | ---: | ---: | ---: | ---: | ---: |
| [GPU compute](coupling-native.png) | 0.436 | 1.112 | 1.850 | 85 | 0.99578 |
| [Hardware queries](coupling-query.png) | 0.434 | 1.107 | 1.848 | 86 | 0.99580 |

Error units are 8-bit RGB levels. The large dark backdrop lowers the full-frame mean. The crop covers columns 350 through 929 and rows 50 through 669, retaining the subject and some background. Both peaks occur at (823, 241), counting from the top left at zero. These measurements cover one pose. They do not test temporal consistency or general renderer equivalence.

## Reproduce

Start with the committed GLB. Use a build with the `gpu` feature, a supported adapter and Blender. For a fresh CAD export, follow the [STEP setup](../step.md) and run the [Rust example](../../examples/coupling.rs) first.

```sh
ironshot examples/coupling.glb --clip 0 --gltf-camera 0 --frames 144 --at 26 --width 1280 --height 720 --gpu --trace 128 --bounces 8 --denoise --studio strip --ray-query -o coupling-query.png
ironshot examples/coupling.glb --clip 0 --gltf-camera 0 --frames 144 --at 26 --width 1280 --height 720 --gpu --trace 128 --bounces 8 --denoise --studio strip --cycles -o coupling-cycles.png
ironshot measure coupling-query.png coupling-cycles.png
```

Drop `--ray-query` for compute traversal. The [gallery check](../../web/tests/compare.mjs) decodes each pair and verifies the displayed numbers against the CLI. The example GLB contains no CAD kernel, external references or scripts.

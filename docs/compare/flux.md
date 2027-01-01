# Flux animated material comparison

[Inspect six matched frames](https://bherbruck.github.io/ironshot/compare/#flux/frame72/web) at one-second intervals. Select a frame and backend, then drag the divider or amplify differences. The unfiltered browser WebGPU mean error ranged from 0.879 to 0.905 RGB levels out of 255. Localized errors near the bright rim reached 139. Denoising and sampling choices change the means.

At frame 72 with identical baked maps, the 960 × 540 lit render differed from Cycles OptiX by 1.448 RGB levels out of 255 for GPU compute and 1.442 for hardware ray queries. Peak error was 121 at (683, 176). This uses the 128-sample denoised settings below with `examples/flux.glb` and `--at 72`. A [Playwright check](../../web/tests/shader-motion.mjs) compares paused frames with held keys, seeks backward, edits one key and reopens the GLB. It exercises WebGPU and CPU separately.

One native compute run returned a black frame at frame 48 while other jobs were active. The comparison rejected it. A repeat produced a mean error of 1.393 and is shown in the gallery. The cause of the black frame remains unconfirmed. Run GPU jobs sequentially and check the output, especially on a busy adapter.

## Mean absolute RGB error out of 255

| Frame | CPU | GPU compute | Ray query | Raw ray query | WebGPU |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 1.435 | 1.350 | 1.344 | 0.897 | 0.901 |
| 24 | 1.575 | 1.487 | 1.482 | 0.901 | 0.905 |
| 48 | 1.479 | 1.393 | 1.387 | 0.876 | 0.880 |
| 72 | 1.532 | 1.448 | 1.442 | 0.882 | 0.885 |
| 96 | 1.589 | 1.503 | 1.497 | 0.875 | 0.879 |
| 120 | 1.496 | 1.410 | 1.404 | 0.881 | 0.885 |

The CPU, GPU compute and ray query columns use denoising. Raw ray query and WebGPU use unfiltered images. The GPU tests used an RTX 4090. All six views use camera 0 with strip lighting at 960 × 540, 128 samples and five bounces. Cycles OptiX received the same Rust-baked textures. To check Blender's original node inputs separately, [compare the unquantized linear EXRs](../blender-shaders.md#check-animated-frames-against-cycles).

## Repeat the lit comparison

Set the frame with `--at`. The reference command needs Blender. For CPU rendering omit `--gpu`. For the ray query result add `--ray-query`, then remove `--denoise` for raw output.

```sh
ironshot examples/flux.glb --clip 0 --gltf-camera 0 --frames 144 --at 48 --width 960 --height 540 --trace 128 --bounces 5 --studio strip --gpu --denoise --cycles -o cycles.png
ironshot examples/flux.glb --clip 0 --gltf-camera 0 --frames 144 --at 48 --width 960 --height 540 --trace 128 --bounces 5 --studio strip --gpu --denoise -o compute.png
ironshot measure compute.png cycles.png
```

For WebGPU open [Flux](https://bherbruck.github.io/ironshot/#flux). Pause, seek to the desired frame, choose the strip studio and set the bounces to five. Select 128 samples and export PNG at a viewport resolution of 960 × 540. The [gallery test](../../web/tests/compare.mjs) measures each pair from disk and verifies the values displayed by the page.

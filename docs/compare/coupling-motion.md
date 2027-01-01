# Animated coupling with a four-sample shutter

[Compare the moving assembly](https://bherbruck.github.io/ironshot/compare/#sweep/frame26/guided) · [Download per-frame measurements](coupling-motion.csv) · [Source GLB](../../examples/coupling.glb)

Pick a frame and switch between GPU compute, hardware ray queries and guided hardware ray queries. The right side stays on Blender Cycles. Choose **Difference ×8** to see where the images disagree. Frame 0 has the largest single-channel difference, at (430, 130) near a bright edge.

## Results

We rendered frames 0, 26, 47, 72, 95, 120 and 143 of the 144-frame clip. All three Ironshot modes used Vulkan. Blender 4.2 used Cycles with OptiX. All four ran on one RTX 4090. Ironshot sampled the GLB and its camera at four times over a 180° shutter and supplied those poses to each renderer. Each tap used 32 path samples per pixel, five bounces, the strip studio and each renderer's denoiser. These comparisons test the exported poses and shading. They do not exercise Blender's own animation evaluation or motion interpolation.

| Ironshot mode vs Cycles | Mean absolute RGB error | Maximum channel error | Mean block SSIM |
| --- | ---: | ---: | ---: |
| Compute | 0.9062 | 161 | 0.99063 |
| Hardware ray queries | 0.9061 | 161 | 0.99064 |
| Guided ray queries | 0.9121 | 161 | 0.99037 |

Each frame is 640 × 360. We use full-frame RGB levels from 0 to 255, including the shared dark backdrop. Means give each frame equal weight. High-contrast edges and residual speckles on the blue flange are visible at normal scale. The averages hide these differences. The same settings can give different results on another device.

This assembly does not show a quality advantage from guiding. Use the default unguided sampler here. The [diffuse relief](../guiding.md#a-difficult-indirect-light-scene) shows a case where guiding helps. The [higher-resolution single-pose comparison](coupling.md) uses different settings.

## Reproduce one frame

Use the CLI with GPU support and Blender 4.2 on PATH. Set `IRONSHOT_BLENDER` to an absolute executable path if necessary. For the guided version, each shutter tap uses 16,384 training paths. Each pair uses the same camera, shutter and output size.

```sh
ironshot examples/coupling.glb --clip 0 --gltf-camera 0 --frames 144 --at 26 --width 640 --height 360 --gpu --trace 32 --bounces 5 --denoise --studio strip --shutter 4 --cycles -o cycles26.png
ironshot examples/coupling.glb --clip 0 --gltf-camera 0 --frames 144 --at 26 --width 640 --height 360 --gpu --trace 32 --bounces 5 --denoise --studio strip --shutter 4 --ray-query --guide 16384 -o guided26.png
ironshot measure guided26.png cycles26.png
```

Remove `--guide 16384` for ordinary ray queries. Remove both `--ray-query` and `--guide 16384` for GPU compute. See [the browser test](../../web/tests/compare.mjs) for the gallery controls and the PNG measurement checks.

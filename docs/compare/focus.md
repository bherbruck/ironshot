# Focus lighting on the animated bearing

[Open frame 19](https://bherbruck.github.io/ironshot/#focus) · [Compare renderers](https://bherbruck.github.io/ironshot/compare/#focus/query) · [Inspect every frame](https://bherbruck.github.io/ironshot/compare/focus/) · [Watch the animation](focus.mp4) · [Frame measurements](focus-frames.csv)

![Exploded steel thrust bearing with a copper cage, a soft elliptical key and a narrow rim light](focus-query.png)

## Frame 19

The reference uses Blender 4.2.0 Cycles with OptiX on an RTX 4090. Ironshot supplies the bearing's geometry, camera, pose, environment and [Focus lights](../area-lights.md). All six paths used 1280 × 720, 256 samples per pixel and eight bounces. The first three Windows paths in the table and Cycles used their respective denoisers. The browser exported the unfiltered accumulation. Native GPU results used Vulkan. Chrome used WebGPU on the same computer.

| Compared with [Cycles](focus-cycles.png) | Mean RGB error | Masked mean | RMS | Peak | Block SSIM |
| --- | ---: | ---: | ---: | ---: | ---: |
| [GPU ray queries](focus-query.png) | 0.808 | 3.142 | 2.493 | 91 | 0.99392 |
| [GPU compute](focus-gpu.png) | 0.808 | 3.142 | 2.493 | 91 | 0.99393 |
| [CPU](focus-cpu.png) | 0.889 | 3.458 | 2.840 | 114 | 0.99275 |
| [GPU compute without denoising](focus-raw.png) | 0.646 | 2.495 | 1.915 | 91 | 0.99503 |
| [Browser WebGPU](focus-web.png) | 0.646 | 2.495 | 1.916 | 91 | 0.99503 |

Errors use levels out of 255. The masked mean discards pixels where all three reference channels are within eight levels of the upper-left pixel. It keeps 232,480 of 921,600 pixels. The GPU paths and WebGPU have their biggest error at (597, 175). The CPU peak is at (671, 570). Coordinates start at the upper left. Inspect the highlights and part silhouettes in **Difference ×8**. The unfiltered desktop GPU image and the WebGPU export differed from each other by 0.0007 levels on average, with a peak of 20. On this shot the desktop denoiser raised the mean error against the reference from 0.646 to 0.808. This observation applies to this sampling budget and scene.

## All 96 frames

The motion comparison uses 960 × 540, 64 samples, eight bounces and 24 fps. Both sequences were denoised. We compared every PNG before video encoding. The [CSV](focus-frames.csv) contains one row per pose. The temporal column starts at frame 1. The loop transition is reported separately.

| Metric | Mean | Worst frame | Worst value |
| --- | ---: | ---: | ---: |
| RGB absolute error | 0.8883 | 82 | 1.0107 |
| Error in signed RGB changes | 0.9245 | 17 | 1.2790 |
| Block SSIM | 0.99241 | 31 | 0.99056 |

The loop transition into frame 0 had a temporal error of 0.5564. The largest single channel difference was 140 at (585, 304) in frame 18. A moving edge can produce large local differences even with a small frame average. The temporal calculation covers all 96 transitions including the seam. It compares changes at fixed pixel locations, without optical flow. See [sequence verification](../verification.md#compare-two-animations).

This study uses one animated assembly. The Blender bridge imports each evaluated pose. These results do not establish support for arbitrary Blender lighting or animation graphs. The bearing is a useful test of highlights on machined metal, with little coverage of participating media or soft materials.

## Reproduce

Build with the GPU feature. Install Blender for the reference, and point `IRONSHOT_BLENDER` at its executable if needed.

```sh
ironshot --studio focus --at 19 --width 1280 --height 720 --trace 256 --bounces 8 --denoise --gpu --ray-query -o focus-query.png
ironshot --studio focus --at 19 --width 1280 --height 720 --trace 256 --bounces 8 --denoise --gpu --cycles -o focus-cycles.png
ironshot measure focus-query.png focus-cycles.png --mask-background 8
ironshot --studio focus --width 960 --height 540 --frames 96 --fps 24 --trace 64 --bounces 8 --denoise --gpu --ray-query -o query
ironshot --studio focus --width 960 --height 540 --frames 96 --fps 24 --trace 64 --bounces 8 --denoise --gpu --cycles -o cycles
ironshot qa query --reference cycles --loop > motion.jsonl
```

For standard GPU compute omit `--ray-query`. Also drop `--denoise` to reproduce the unfiltered image. Omit both GPU flags for CPU. The browser capture used a 1280 × 874 window with a 16:9 scene viewport. Choose **Studio → Path tracing → 256 samples**, **PNG size → 1280 px long edge**, and eight bounces under **Camera & light paths**. Export the PNG at frame 19 with Focus lighting. Choosing **Current view** saves the progress visible at the time of the click.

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

## Choosing a preview budget

For this assembly, use the raster preview to check pose and framing. For a quick look at reflections, try **16 samples with spatial denoising**. It averaged 1.123 levels of RGB error against the 64-sample denoised Cycles sequence. At 64 samples, spatial denoising improved that to 0.888.

Each row covers all 96 poses at 960 × 540. The reference stays fixed as the Ironshot sample count changes. Follow a filter link to see frame 17 at full size, or open the [Cycles reference](focus/cycles/f000017.png). The [864 per-frame measurements](focus-samples.csv) include the last-to-first transition in row 0 of each run.

| Samples | Filter · frame 17 | Mean RGB error | Mean change error | Change at loop | Mean block SSIM |
| ---: | --- | ---: | ---: | ---: | ---: |
| 4 | [None](focus/samples/raw4.png) | 3.685 | 3.096 | 1.455 | 0.90528 |
| 4 | [Spatial](focus/samples/denoised4.png) | 2.196 | 2.257 | 1.145 | 0.95027 |
| 4 | [Temporal](focus/samples/temporal4.png) | 2.116 | 2.079 | 3.269 | 0.97256 |
| 16 | [None](focus/samples/raw16.png) | 1.808 | 1.701 | 0.860 | 0.95732 |
| 16 | [Spatial](focus/samples/denoised16.png) | 1.123 | 1.225 | 0.703 | 0.98493 |
| 16 | [Temporal](focus/samples/temporal16.png) | 1.580 | 1.574 | 1.866 | 0.98314 |
| 64 | [None](focus/samples/raw64.png) | 1.034 | 1.001 | 0.553 | 0.98440 |
| 64 | [Spatial](focus/query/f000017.png) | 0.888 | 0.925 | 0.556 | 0.99241 |
| 64 | [Temporal](focus/samples/temporal64.png) | 1.333 | 1.364 | 1.355 | 0.98661 |

Temporal filtering helped the four-sample mean, but its worst change error was at the loop. Each run begins at frame 0 with empty history. Temporal mode varies the seed each frame, so both history and noise differ from the spatial runs. The 16- and 64-sample spatial runs had lower errors than their temporal counterparts. This result applies to this moving, reflective assembly and the specific reference above.

To repeat the sweep, render the `cycles` directory once using the command below. Set the Ironshot `--trace` count to 4, 16 or 64. Omit `--denoise` for unfiltered output or replace it with `--temporal` to accumulate history. Use a fresh output directory for each run, then compare it against `cycles` with `qa --reference` and `--loop`.

## Render time

The Windows x64 build ran on an RTX 4090 with Vulkan, driver 621.01 and ten Rayon threads. Each entry reports the median of three full-sequence frame averages from the CLI. The timer includes pose evaluation, rendering and any requested denoising. It excludes file encoding, display and host application work. Shader caches and device load can affect the first frame.

| Scene | Frame size | Settings | Mean time per frame |
| --- | --- | --- | ---: |
| F6 coupling, 144 frames | 1280 × 720 | GPU raster preview | 2.71 ms |
| Bearing, 96 frames | 960 × 540 | GPU raster preview | 1.66 ms |
| Bearing, 96 frames | 960 × 540 | Vulkan ray queries, 64 samples, eight bounces, spatial denoising | 154.03 ms |

In single extra passes over the bearing, four samples took 11.35 ms/frame unfiltered and 21.95 ms/frame with spatial denoising. At 16 samples those times were 31.87 and 45.01 ms/frame. At 64 samples the unfiltered pass took 141.78 ms/frame. To measure another budget, change `--trace` in the last command. Remove `--denoise` for the unfiltered pass.

The GPU tracer checks each visible part's bounds against the light's beam before choosing a sampler. It can skip the extra sampling code when the beam footprint will always be larger in area than the panel. The optimized build reproduced every pixel of the 96 original Ironshot frames on this device. The [test](../../src/gpu/trace/world.rs) covers all 96 poses, volume events and narrow beams.

```sh
ironshot examples/coupling.glb --clip 0 --gltf-camera 0 --frames 144 --studio focus --gpu --width 1280 --height 720 --bench
ironshot --gpu --studio focus --width 960 --height 540 --frames 96 --fps 24 --bench
ironshot --gpu --ray-query --studio focus --width 960 --height 540 --trace 64 --bounces 8 --denoise --frames 96 --fps 24 --bench
```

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

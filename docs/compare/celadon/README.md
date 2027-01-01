# Celadon

[Compare the original and port](https://bherbruck.github.io/ironshot/compare/celadon/) · [Open the live scene](https://bherbruck.github.io/ironshot/#celadon)

Anomaly authored [Celadon](https://github.com/anomalyco/bloodshot/blob/b3410cf13dd76f8be7ca1764714662fd9fe2e0d2/src/examples/flagship/celadon.blood) for Bloodshot. The [Rust adaptation](../../../src/celadon.rs) uses the same 144-segment lathe, rounded foot, sweep, surface parameters, fixed-flux softboxes and moving 49 mm camera at f/5.6. One scene unit represents 100 mm. The camera rises from 220 to 1,700 ms and tracks focus on the nearest lip. The Rust settings expose lift start in seconds, key position and width, and coat roughness. See the [MIT license](../../../LICENSE).

The three files named `bloodshot-*.png` were rendered with the original Linux Bloodshot 0.1.2 CLI on CPU. The Ironshot frames were traced on an RTX 4090 using Vulkan. All are 960 × 540. The two-second [project](../../../examples/celadon.json) runs at 60 fps. The browser uses the same geometry and camera, a live preview filter and its own display settings.

| Frame | Time | Guided RGB MAE | OIDN CUDA RGB MAE | Guided peak | OIDN peak |
| --- | ---: | ---: | ---: | ---: | ---: |
| Foot · 0 | 0.000 s | 3.220 | 3.213 | 71 | 53 |
| Rim · 57 | 0.950 s | 3.371 | 3.365 | 91 | 65 |
| Interior · 119 | 1.983 s | 3.355 | 3.350 | 78 | 65 |

The silhouettes align closely. Ironshot has a brighter interior, and the reflection at the foot changes with filtering. Light sampling, coverage, shutter integration, bloom kernel and denoising differ from the source. Matching the scalar grade settings does not reproduce Bloodshot's entire cinema pipeline.

## Reproduce

Run from the Ironshot checkout with both binaries on your path. Change 57 to 0 or 119 to compare the other poses.

```sh
bloodshot demo celadon --size 960x540 --at f57 --still bloodshot-57.png
ironshot --project examples/celadon.json --gpu --trace 48 --bounces 5 --at 57 --width 960 --height 540 --log-contrast 1.03 --vignette 0.16 --bloom 0.042 -o guided-57.png
ironshot measure guided-57.png bloodshot-57.png
```

For the CUDA comparison, configure [Open Image Denoise](../../denoising.md), add `--oidn --oidn-device cuda` and write to `cuda-57.png`. To render all 120 frames, omit `--at 57` and set the output to a directory.

## Full camera move

The [synchronized playback](motion.mp4) pairs the original on the left with the guided Rust render on the right. The [120 per-frame measurements](motion.csv) use 480 × 270 PNGs before compression. RGB MAE averaged 3.351 and ranged from 3.248 at frame 0 to 3.402 at frame 55. Mean block SSIM was 0.9873. These scores compare corresponding frames. They do not measure flicker.

With Bloodshot, Ironshot, Node and FFmpeg on your path, run `node docs/compare/celadon/motion.mjs /path/to/new/workdir`. This regenerates the CSV and silent side-by-side video. To use renders from separate machines, place the original files under `bloodshot/f0.png` through `bloodshot/f119.png` and the port under `ironshot/f000000.png` through `ironshot/f000119.png` in that work directory and append `--reuse`.

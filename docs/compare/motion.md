# Comparing native Bloodshot edits

[Play the edit](https://bherbruck.github.io/ironshot/compare/#motion/play) or [compare frame 84](https://bherbruck.github.io/ironshot/compare/#motion/frame84). Use the divider and Difference ×8 on any of the nine frames. The player shows the Ironshot export. The comparison uses individual lossless PNGs from both applications.

## What runs in each application

The same [authored JSON](../../examples/bloodshot/motion.json) links three 24 fps child compositions. It transforms their images at 30000/1001 fps, using Bézier curves to move between an assembly, four materials and a fan. Each child applies a frame effect with a soft shadow. The fan uses a separate backing layer. The source movies and still image are identical in both applications.

The reference is [Bloodshot 0.1.2](https://github.com/anomalyco/bloodshot/releases/tag/v0.1.2), Linux x86-64 on Ubuntu 24.04 via WSL, with the Vulkan compositor selected by `auto`. Ironshot used its Rust CPU compositor on Windows x64 with FFmpeg for decoding. Both rendered 960 × 540. This checks the edit and the nested frame sampling. It does not compare the two path tracers.

| Frame | Mean absolute RGB error out of 255 | RMS | Peak | Block SSIM |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 0.094 | 0.727 | 53 | 0.999038 |
| 37 | 0.441 | 1.864 | 109 | 0.996208 |
| 48 | 0.255 | 1.084 | 54 | 0.998212 |
| 84 | 0.496 | 1.977 | 93 | 0.995700 |
| 86 | 0.695 | 2.718 | 91 | 0.995289 |
| 96 | 0.135 | 1.192 | 75 | 0.998539 |
| 128 | 0.675 | 3.248 | 150 | 0.995735 |
| 135 | 0.534 | 2.462 | 69 | 0.996396 |
| 138 | 0.457 | 2.768 | 153 | 0.996350 |

Across [all 144 frames](../../web/tests/motion-results.md), the largest mean RGB error for the Windows CLI occurred at frame 86. The largest channel error was 153 at (901, 243) along the slanted edge of the right card in frame 138. The averages cover the full image, including the stationary background. Look at edges and shadow falloff at full resolution. Decoder versions, floating-point precision and raster filters can change the results.

## Reproduce the comparison

With both CLIs, FFmpeg and ffprobe on PATH, start from the repository root and use a fresh output directory.

```sh
mkdir pairs
project=examples/bloodshot/motion.json
bloodshot project validate "$project"
ironshot project validate "$project"
for frame in 0 37 48 84 86 96 128 135 138
do
  bloodshot project still "$project" --engine auto --at "$frame" -o "pairs/$frame-ref.png"
  ironshot project still "$project" --at "$frame" -o "pairs/$frame.png"
  ironshot measure "pairs/$frame.png" "pairs/$frame-ref.png"
done
```

To check the published images without Bloodshot, run `ironshot measure docs/compare/motion-frame84.png docs/compare/motion-frame84-bloodshot.png`. The [browser test](../../web/tests/compare.mjs) checks each displayed measurement against the decoded image pair. See the [import guide](../bloodshot.md) for supported fields, limits and portable packaging.

# Looking through the glass dial

[Inspect the current render](https://bherbruck.github.io/ironshot/compare/#glass/query) or [start with the earlier build](https://bherbruck.github.io/ironshot/compare/#glass/legacy). Drag the divider over the inner ring. Choose **Difference ×8** to amplify the absolute RGB difference from Blender Cycles. The browser scales both images for display. All measurements below use the original 1280 × 720 PNGs with no resizing or masking.

| Traversal | Mean absolute RGB error vs Cycles | RMS | Peak | Mean absolute RGB error vs compute |
| --- | ---: | ---: | ---: | ---: |
| [Ray queries before fix](glass-legacy.png) | 2.134 | 5.319 | 181 | 0.81870 |
| [Ray queries](glass-query.png) | 1.539 | 4.695 | 181 | 0.00217 |
| [GPU compute](glass-native.png) | 1.538 | 4.694 | 181 | 0 |

All values use 8-bit display channels. The first largest difference against [Cycles](glass-cycles.png) is at (402, 533), counting from the top left starting at zero. Bright reflections near the rim remain a challenge. The ray query and compute images differ by up to 23 levels on individual channels even after the [short-ray correction](../ray-query.md).

## Run the shot

Use the Windows x64 [relighting build](https://github.com/bherbruck/ironshot/releases/tag/relight-preview) to reproduce the earlier render and the [precision build](https://github.com/bherbruck/ironshot/releases/tag/precision-preview) for the new render. Generate the dial once from the repository and use the same GLB for each run. Change the output filename between runs.

```sh
cargo run --locked --release --example material_graph -- dial.glb
ironshot dial.glb --gpu --ray-query --trace 128 --bounces 8 --denoise --studio softbox --width 1280 --height 720 --zoom 1.57 --pitch 19 --material glass --ground -o glass-query.png
ironshot measure glass-query.png docs/compare/glass-cycles.png
ironshot measure glass-query.png docs/compare/glass-native.png
```

Check that the CLI reports hardware ray queries. Omitting `--ray-query` selects GPU compute. Replace it with `--cycles` for the [reference setup](../cycles.md). The measurements use an RTX 4090 on Windows with Vulkan driver 621.01 and the repository's Blender 4.2.0 OptiX reference. Each path uses its normal denoiser. The regenerated compute render matched every RGB value in the stored compute image. This check covers one still.

[The browser test](../../web/tests/compare.mjs) checks each gallery entry against CLI measurements and exercises the keyboard, links, difference view and mobile layout. With the [browser test dependencies](../browser.md) installed, run `node web/tests/compare.mjs path/to/ironshot`.

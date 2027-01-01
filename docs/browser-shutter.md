# Motion blur in the browser

[Open the swipe study](https://bherbruck.github.io/ironshot/#shutter) or choose **Studio → Film JSON · Bloodshot v1 → motion blur** in the offline viewer. The film opens on frame 37 of 144. Look at the blue fasteners on the left and the rings on the right. Both cards are in motion. The center arrow remains legible.

| One sample | 16 samples at 125° |
| --- | --- |
| ![Card edges and fasteners at frame 37](swipe-sharp.png) | ![The same frame with motion blur](swipe-blur.png) |

## Adjust the shutter

1. Choose **Shutter** on the sequence toolbar. Enter a sample count from 1 to 16 and a whole angle from 0° to 360°. Press Tab to apply the edit. **Undo** restores the previous pair.
2. Set one sample or an angle of zero for a sharp frame. At 180° the shutter spans half a frame. For this shot, 125° at 30000/1001 fps covers about 11.6 milliseconds. More samples reduce the gaps between moving edges and cost more render time.
3. Choose **Edit composition** to give a linked shot its own shutter. Choose **← Film** to return. **Save project** keeps both settings. **Film + assets ZIP** includes the native JSON and media.
4. Play to check timing with a single center sample. Pause to see the full exposure. Still and movie export use the saved sample count. Playback can skip frames when decoding and compositing take longer than a frame.

The display uses Rust and WebAssembly for linear compositing on both CPU and WebGPU viewers. WebGPU can render 3D layers. Video decoding uses the browser. Each shutter sample is composited before averaging linear RGB weighted by coverage. This preserves transparent edges and avoids grading intermediate samples.

The [Bloodshot v1 study](../examples/bloodshot/shutter.json) keeps clip membership, fades and decoded pictures on the frame clock. Transforms and effects can move within that frame. A linked child renders at its own rate and integrates its own shutter before the parent composites it. An unlocked native timeline can cross a cut during a single exposure. Explicit picture clocks continue to select one picture per frame.

The browser checks for 128 MiB of simultaneous decoded pictures per timeline, including the distinct pictures across an exposure. Repeated uses of one child frame share its linear render. For large sources, reduce source dimensions or sample count. This limit excludes working canvases, encoded media and decoder storage.

## Reproduce the comparison

For the original H.264 sources, follow [the linked film instructions](browser-compositions.md) with `shutter.json` in place of `motion.json`. Select the **swipe** marker. The built-in study uses WebM for wider browser support. Browser codecs, color conversion and antialiasing can affect the PNG.

With FFmpeg and ffprobe on PATH, run from the repository root.

```sh
ironshot project still examples/bloodshot/shutter.json --at @swipe -o swipe.png
ironshot project still examples/bloodshot/shutter.json --at 37 --shutter 1 -o sharp.png
ironshot project render examples/bloodshot/shutter.json -o swipe.mp4
bloodshot project still examples/bloodshot/shutter.json --at 37 --engine vulkan -o reference.png
ironshot measure swipe.png reference.png
```

The table compares 960 × 540 PNGs from the Windows CLI and Chrome on the CPU with Bloodshot 0.1.2 using Vulkan under WSL. All three read the same original media. Values are mean absolute RGB channel error and maximum channel error on a 0–255 scale. These seven checks cover the first frame, both sides of the first swipe, a hold and two later swipes.

| Frame | CLI mean | CLI peak | Chrome mean | Chrome peak | Chrome vs CLI mean |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 0.094 | 53 | 0.357 | 53 | 0.292 |
| 36 | 0.209 | 28 | 0.358 | 28 | 0.204 |
| 37 | 0.237 | 28 | 0.355 | 28 | 0.171 |
| 38 | 0.265 | 38 | 0.346 | 38 | 0.118 |
| 64 | 0.32 | 53 | 0.363 | 53 | 0.043 |
| 85 | 0.282 | 32 | 0.749 | 32 | 0.537 |
| 133 | 0.248 | 28 | 0.756 | 28 | 0.641 |

With the built-in WebM media, the WebGPU viewer's PNG at frame 37 had mean error 0.569 and peak 29 against the same Bloodshot reference. Reopening the exported native bundle in the CLI gave mean error 0.358 against that browser PNG. Disabling blur and undoing the change restored the original browser pixels exactly.

## Test the clocks independently of compression

Run `node --test "web/tests/*.test.mjs"`, then install `playwright-core` and set `CHROMIUM` to your browser executable. Run the [render comparison](../web/tests/shutter.mjs) with `node web/tests/shutter.mjs /path/to/ironshot dist/ironshot.html`. Repeat with `REQUIRE_GPU=1`. Each run checks 48 frames through four import paths with synthetic layers, cuts, dissolves, linked compositions and an animated model. In the Chromium test on Windows, all 192 comparisons on each backend matched the native pixels exactly. This result is specific to these fixtures and the tested devices.

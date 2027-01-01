# Browser viewer

[Open the live viewer](https://bherbruck.github.io/ironshot/). GitHub Pages serves the same file as the offline download. Pushing an updated `dist/ironshot.html` to main deploys it automatically.

Download [ironshot.html](../dist/ironshot.html) using GitHub's download button and open the saved file in a browser. The page embeds Rust WebAssembly, shaders, controls and notices. It makes no network requests and needs no server. The two built-in scenes are generated at runtime.

The viewer starts paused at the first frame. Use the scene menu to switch between the exploded thrust bearing and the planetary gear train. Open a local model for a turntable animation. For animated glTF or GLB, the viewer plays the first transform clip with a fixed camera. Model data stays in the browser.

| Control | Action |
| --- | --- |
| Space or play button | Start or pause |
| Left / right arrows | Step one frame |
| Timeline | Seek to an absolute pose |
| Drag or touch | Orbit relative to the image |
| Wheel, pinch, + or − | Zoom |
| R, double click or fit button | Reset view |
| Projection | Perspective or orthographic |
| Backend | Switch between available renderers |
| Studio | Change materials, lighting, rotation, ground plane and exposure |
| HDR | Load a local Radiance panorama, up to 16 MiB and 4,194,304 pixels |
| Quality | Choose 32, 128 or 512 paths per pixel, or turn refinement off |
| Export PNG | Save the current canvas image without the controls |

The WebGPU path submits the same Rust preview pipeline and WGSL shaders as the desktop renderer. A fullscreen triangle transfers the color attachment to the browser surface. A separate Canvas2D surface uses the Rust CPU rasterizer compiled to Wasm when WebGPU is unavailable, initialization times out, or the device is lost. CPU playback uses a smaller image budget to keep interaction responsive. Browser playback samples absolute time and can skip frames on slower devices.

On a supported WebGPU device the image starts refining after 280 ms of stillness. Moving the view or playing the animation returns to rasterization. GPU preview uses material factors. Texture detail, glass, area-light shadows and indirect reflections resolve during path tracing. Export PNG saves the current image, so wait for refinement to finish for a cleaner still. CPU fallback uses rasterization only. For GIF, EXR, movie or frame sequence export use the [native CLI](studio.md).

The viewer accepts GLB, self-contained glTF, OBJ and STL with the same geometry restrictions as the native importer. Embed glTF buffers and images. The first clip can contain up to one million combined sampler input and output entries. Browser limits are 32 MiB, 500,000 triangles, 1,500,000 vertices and 8,192 placed primitives. The preflight checks count declared glTF placements, including unused nodes.

## Build the offline artifact

Use Node 20 or later and the Rust toolchain pinned in this checkout. Run from the repository root.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.129 --locked
node web/build.mjs
```

The build writes `target/viewer/index.html` under Cargo's target directory. Copy it to `dist/ironshot.html` to refresh the checked-in distribution. The build also leaves the generated JS and Wasm files for integration in another frontend. Set `WASM_BINDGEN` to override the CLI executable path. The version must match Cargo.lock.

## Embed in another browser application

Load the generated `ironshot.js` as a classic script. Pass the Wasm URL to the initializer. Keep a player for each independent scene and reuse the GPU device for the destination canvas. A canvas that has already supplied a WebGPU context cannot switch to Canvas2D, so keep two canvases. The [viewer code](../web/app.js) demonstrates switching and playback.

```js
await wasm_bindgen({module_or_path: "./ironshot_bg.wasm"});
const player = new wasm_bindgen.Player("bearing");
const gpu = await wasm_bindgen.WebGpu.attach(canvas);
const [width, height] = [960, 540];
player.pose(0.25, width / height, 0, 0, 1, false);
gpu.draw(player, width, height);
// After movement stops, repeat on subsequent animation frames to refine.
if (!gpu.trace_error()) gpu.refine(player, width, height);
// Release on teardown.
gpu.free();
player.free();
```

For a CPU-only canvas, pass `player.pixels(width, height)` to `context.putImageData(image, 0, 0)`. For local import use `player.open(file.name, new Uint8Array(await file.arrayBuffer()))`, then call `pose(phase, aspect, yaw, pitch, zoom, orthographic)` before drawing. Angles are radians and one complete loop spans phases 0 to 1.

## Verify

```sh
node --test web/tests/timeline.test.mjs
npm install --prefix web --no-save --package-lock=false playwright-core@1.66.1
node web/tests/browser.mjs dist/ironshot.html
```

To test the running Docker viewer, use `node web/tests/browser.mjs http://localhost:8080/` instead of passing the file path. Set `CHROMIUM` to the executable path of an installed Chromium if Playwright has no matching browser in its cache. Set `REQUIRE_GPU=1` to require WebGPU in the second run. The first run always hides WebGPU and exercises the CPU fallback. Both runs validate local imports, failure recovery, timeline controls, resizing, PNG contents and the absence of additional HTTP requests from the page. Tests ran on Chromium under Windows, including a simulated portrait viewport.

# Export lighting passes in the browser

Open the offline viewer, choose a model and pause on the frame you want.
Select **WebGPU**, then open **Studio** and set **Path tracing** to 32,
64, 128, 256 or 512 samples. Choose **EXR size**, optionally check **Transparent
background**, then press **Export lighting EXR**. The output keeps the
viewport aspect ratio and the current camera, lens, lighting, finishes and
bounce depth. Exposure and display tone mapping stay out of the file.

This command renders a single 3D source frame. It is hidden during sequence
playback mode, with tracing turned off or when WebGPU tracing is unavailable.
Switch from **Sequence** to the source shot to render it. The usual PNG,
GIF and WebM settings are independent of this export. Press Escape or
**Cancel render** to discard a job. Changing the view or export parameters
also cancels it. A band already submitted to the GPU can finish after you
cancel. The viewer downloads only complete files.

## Compositing

The single-part OpenEXR contains 34 full-precision float channels. In a
linear compositor, add these ten RGB passes to reconstruct
`ViewLayer.Combined.R/G/B`. Use `ViewLayer.Combined.A` for coverage.

| Passes under `ViewLayer` | Contribution |
| --- | --- |
| `DiffDir`, `DiffInd` | Diffuse direct and indirect |
| `GlossDir`, `GlossInd` | Glossy direct and indirect |
| `TransDir`, `TransInd` | Transmission direct and indirect |
| `VolumeDir`, `VolumeInd` | Volume direct and indirect |
| `Emit` | Emission seen by the camera |
| `Env` | Visible background |

All passes use the same samples as beauty. RGB already includes the
material color and is premultiplied. Apply the display transform after
summing the passes. A transparent background removes direct camera misses
while leaving the lighting and reflections intact. Per-source groups,
geometry channels and Cryptomatte are available in the native workflow.

The file uses uncompressed scanlines, about 136 bytes per pixel.
A 640 × 360 image needs about 31 MB and a 1920 × 1080 image about 282 MB.
Choose a 640 px or smaller long edge for imports into the viewer as a
linear plate under its 64 MiB limit. For larger images, use a desktop
compositor. The browser still needs room for the complete download and
a separate GPU film.

## Embedding

`WebGpu.light_passes(player, width, height, samples, transparent)` snapshots
the scene into a separate job. Each dimension must be 1–1920 pixels, with
1–512 samples. Await one `job.next_band()` at a time and append its byte
array in order. The first band includes the header and row offsets. Check
`job.rows_written()` after each call. Call `job.free()` once no read is
pending, including after cancellation or an error. See
[the viewer helper](../web/passes.js) for an example.

The integrator shares the native capture shader and accumulates the ten
passes in the picking buffer's spare space. The mapped readback buffer
is capped at 8 MiB and reused. The job waits for each GPU mapping
asynchronously and returns complete scanlines to the browser. The normal
viewport uses its original shader and does no pass readback.

Run `node web/tests/passes.mjs --unit` to check export lifecycle handling
without a GPU. Run `node web/tests/passes.mjs path/to/viewer/index.html`
with the same Chromium and Playwright setup as the
[browser tests](browser.md) to check cancellation, opaque and transparent
downloads, scanline offsets, coverage and pass reconstruction on WebGPU.

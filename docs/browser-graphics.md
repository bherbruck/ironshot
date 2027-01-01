# Reopen a motion graphics edit in the browser

The [coating edit](../examples/bloodshot/coating.json) combines a movie of a coupling with a gradient, an animated title group, text labels, swatches and a path that draws across the bottom. All 16 tracks run for 144 frames at 24 fps.

[Launch the editable film](https://bherbruck.github.io/ironshot/#titles) to start at **explode** with the headline selected. Change **Text**, **Size** or **Ink**, then click away to apply. **+ Text** adds a layer at the playhead. Use **Undo** to restore the last edit. The built-in version uses [VP9](../web/coated.webm) for playback without H.264 support. This movie is embedded in the HTML, including in the offline download.

The editor accepts 32 shots on up to 32 tracks. The compositor handles [text paths](bloodshot-text.md), [shapes and gradients](bloodshot-generators.md), [groups and track mattes](groups.md), the [ten blend modes](blend-modes.md) and [18 clip effect types](bloodshot-effects.md). Set complex paths, groups and effect controls in the source JSON. Import and save preserve these settings. Video decoding and layer scheduling run in the browser. The Wasm module uses the same Rust text shaping, vector drawing, transforms, effect calculations and blend operators as the CLI. The WebGPU backend can supply 3D layers. Picture compositing runs on the CPU in both modes.

**Smooth edges** is on by default. Turn it off on individual titles for single-sample outlines like those used by Bloodshot's animated and tracked glyphs. This changes edge coverage before compositing, so opacity animation still works. Static labels generally benefit from smoothing. The native film stores this preference as `"antialias": false` on the text generator. It is an Ironshot extension. Omit it when authoring JSON for Bloodshot itself.

## Open the original MP4 version

1. Open the [viewer](browser.md) in Chrome with H.264 playback. Choose **Studio → Film JSON · Bloodshot v1 → Open film**. Select `coating.json` and [coated.mp4](../examples/bloodshot/coated.mp4) together. The example directory contains other edits, so select just these two files.
2. In **Program**, start at frame 0. The title is hidden. Use **Markers → 26 · explode** to see the title and the separated parts. **72 · seated** shows the reassembled coupling.
3. Return to **26 · explode**. Choose **Studio → PNG still → Project canvas**, close Studio and select **Export PNG**. Compare the 960 × 540 download with the native [frame 26 reference](compare/title-frame26.png).

![Native frame 26 with the Thin film title beside the exploded coupling](compare/title-frame26.png)

The example uses the viewer's bundled DejaVu Sans, Sans Bold and Sans Mono faces. Matching the fonts matters for character spacing and the reveal animation. The [native comparison](compare/title.md) includes a second render with platform defaults to show the difference.

## Keep the edit

- **Save project** packages the edit, playhead and original movie in one `.ironshot` file. Reopen it with **Open project**. The file includes the complete movie even if you trim a clip.
- **Save JSON** writes an Ironshot [film](film.md). Reopen `film.json` together with `coated.mp4` using **Open film**. Keep the original v1 JSON for Bloodshot. For other edits, include any referenced local fonts, LUTs and media in the selection.
- **Film + assets ZIP** exports a native film, external fonts, LUTs, video and any DejaVu fonts used for symbolic titles. The ZIP includes their license. Unzip before opening on another machine. Explicit font files preserve the face, though font metric rounding and tabular feature selection can still differ from the symbolic preset. Use a specific font file on both sides for the closest match.

## Check a viewer build

From the checkout root, set `CHROMIUM` to a Chrome executable with H.264 playback if the browser installed for Playwright lacks that codec. Pass a built HTML file or the URL of a running viewer.

```sh
npm install --prefix web --no-save --package-lock=false playwright-core@1.66.1
node web/tests/graphics.mjs dist/ironshot.html
```

The [Playwright test](../web/tests/graphics.mjs) disables WebGPU, imports through the file chooser and inspects the downloaded PNGs. It checks the hidden title and empty progress path at frame 0. It then compares the marker seek, the playhead restored from the portable project and the reopened native film against the same Windows CLI render. Each import starts in a fresh document.

| Check at frame 26 | Required result |
| --- | --- |
| RGB error over the full canvas, in 8-bit channel levels | Mean absolute error ≤ 3 and RMS ≤ 11 |
| Bright title pixels in the 370 × 114 title rectangle | At least 6,300 pixels with all channels above 165 |
| Title shape | Intersection divided by union of the bright masks ≥ 0.85 |
| Orange pixels along the progress path | Count within 16 pixels of the reference |

The RGB tolerances allow small differences in video decoding. The title and path checks catch missing graphics that occupy little of the frame.

For a separate numerical check of every clip effect, pass a native executable and viewer path to `node web/tests/effects.mjs ./target/release/ironshot dist/ironshot.html`. This compares a different clip on each frame, using a gradient over a contrasting backdrop. It exercises one configuration per effect.

For Chromium builds without H.264, run `node web/tests/graphics.mjs dist/ironshot.html --graphics-only`. This substitutes a solid for the movie in memory. It checks the title, path and both save formats. Movie embedding and full-frame RGB comparison require the default run.

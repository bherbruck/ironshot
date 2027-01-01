# Edit linked compositions in a browser

[Open the three-part study](https://bherbruck.github.io/ironshot/#motion). In the offline viewer, choose **Studio → Film JSON · Bloodshot v1 → linked clips**. The film lasts 144 frames. Each moving card is a separate 768 × 460 canvas running at 24 fps. The containing film runs at 30000/1001 fps.

## Edit a shared shot

1. At the **fan** marker, choose **Edit composition** on the selected card. Parent frame 96 maps to frame 76 inside the fan composition. The fan has a background, a video and its own placement.
2. Choose **Text** and change the new title to **Airflow**. The new layer starts at the current child frame. Changes affect every use of this composition where the source time reaches the new layer.
3. Choose **← Film**. The playhead returns to the parent. **Undo** restores the earlier version across all linked shots. You can also undo a single change while editing a child.

Each child has its own time base. Parent trims, offsets, reverse playback and holds select a child picture. Reusing the same picture shares a render. Using different times on the same screen keeps distinct pictures. The compositor passes floating-point linear RGB and the native frame's 8-bit coverage to the parent. The display transform runs after compositing. Parent and child editing use separate playheads.

## Open the source files

In a browser with H.264 playback, select these seven files together using **Open film**. They are in [examples/bloodshot](../examples/bloodshot) and the desktop archive's `bloodshot` directory.

- `motion.json` is the parent.
- `assembly.json`, `alloy.json` and `fan.json` are the linked projects.
- `coupling.mp4`, `openpbr.png` and `airflow.mp4` supply the pictures.

Only select JSON files for this edit. With **Open folder**, keep the relative paths from each child to its media. Reopen the selection to read external edits. The built-in study uses VP9 copies of the movies and keeps their dimensions, frame counts and cadence.

## Take the film with you

- **Save project** writes a version 6 `.ironshot` with editable child tracks and shared original assets. Reopen with **Open project**.
- **Save JSON** writes a native film with the child tracks under `compositions`. Use **Film + assets ZIP** to include the footage, fonts and LUTs. Extract it and run `ironshot project still film.json --at @fan -o fan.png` with FFmpeg and ffprobe installed.
- Project and film saves include the containing timeline even while editing a child. Still and movie exports render the timeline currently visible. The files are snapshots. Saving leaves the linked JSON files on disk untouched.

## Scope and verification

Use up to four direct children with up to 8,294,400 total canvas pixels. Each timeline supports up to 32 picture shots. Child timelines accept plates, generated graphics and effects. Add audio in the parent. Each child can have [its own shutter](browser-shutter.md). Child 3D scene tracks and deeper nesting are outside the browser path. A child edit that would leave a parent shot pointing past the end of the child is rejected.

For a comparison with the [native and Bloodshot references](compare/motion.md), follow the [browser test setup](browser-graphics.md#check-a-viewer-build) and run the following command with H.264 support.

```sh
node web/tests/compositions.mjs dist/ironshot.html --compare
```

The six PNG exports at frames 0, 37, 48, 84, 96 and 135 had mean absolute RGB errors between 0.043 and 0.795 levels out of 255 against the native reference and between 0.298 and 0.909 against Bloodshot 0.1.2 in Chrome on Windows. These are whole-frame averages on the original MP4 edit using shared footage. They include decoding, resampling and compositing. They do not measure 3D rendering quality. Use `--graphics-only` in place of `--compare` to exercise placement, project round trips and editing in a browser without H.264.

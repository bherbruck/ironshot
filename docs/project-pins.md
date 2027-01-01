# Tracking artwork in a Bloodshot project

[Open the drawing board](https://bherbruck.github.io/ironshot/#pin) or [open the deforming grid](https://bherbruck.github.io/ironshot/#weave). Pause, scrub and export a PNG. Both studies are built into the offline viewer, including the observation files. They need no network access or video decoder.

## Two clocks, one position

The [drawing](../examples/bloodshot/pin.json) places five layers on the same [recorded plane](../examples/bloodshot/deck.track). Its 144 project frames run at 24 fps. The track advances at eight observations per second. At frame 36 the drawing uses observation 12. Frame 37 is one third of the way to observation 13. The nameplate follows its own rectangle inside the board.

The [ribbon](../examples/bloodshot/weave.json) binds 15 layers to a [17 × 5 surface](../examples/bloodshot/weave.track). Observation 1 starts at project frame 0. The surface advances by half an observation per frame. At frame 24, look for the round fiducial at the crossing. The sampled point is in authored canvas coordinates with the origin at the upper left.

```sh
ironshot project sample examples/bloodshot/pin.json --clip drawing --uv 0.5 0.5 --from 36 --to 39
ironshot project still examples/bloodshot/pin.json --at @swing -o drawing.png
ironshot project sample examples/bloodshot/weave.json --clip weave --uv 0.5 0.5 --from 23 --to 26
ironshot project still examples/bloodshot/weave.json --at @rise -o ribbon.png
ironshot project render examples/bloodshot/weave.json -o ribbon.mp4
```

The CLI needs FFmpeg for the last command. Use a directory as the output to render a PNG sequence instead.

## Binding a layer

Add a `pin` to a v1 picture clip. Specify a local path relative to the document. For a constant tracking rate use a positive rate and an optional signed offset in tracking frames.

```json
{
  "path": "deck.track",
  "rate": "8",
  "in": 0,
  "loss": "hold",
  "min_confidence": 0.4
}
```

For a tracked movie, replace `rate` and `in` with `"plate": "clip-id"` or `"plate": {"src": "movie", "track": 0}`. The importer resolves the displayed source picture for each frame. A cut must have exactly one matching plate throughout the overlay. A clone must use matching source pictures. Import the original v1 project again after changing the source edit. Native films store the resolved picture numbers.

- `hold` reuses a previous usable observation. `hide` makes a missing observation transparent. `error` rejects an unusable span. Interpolation stops at a gap. Seeking directly resolves the same position as stepping through the edit.
- A plane uses the tracking rectangle or four custom `surface.corners` in reference coordinates. Corner offsets animate in tracking time. A mesh supplies its own grid. Depth samples resolve overlapping faces and hide points on the back.
- The compositor warps premultiplied linear color. `after_effects` counts effects before the warp and defaults to the full effect count. For example, a shadow after the pin stays in canvas units. The clip and group poses follow the warp.
- Baked cloth can control UV deformation, shading, sheen and occlusion. Ink, embroidery, vinyl and foil are procedural approximations. The renderer estimates a local footprint on the visible triangle. Relief, fold edges and finish highlights can differ from Bloodshot.

## Move the film

In the browser, select the v1 JSON and its track together. Keep filenames unique. Save a viewer project to retain editable trims or export the film ZIP for native rendering. Clip speed and source replacement are disabled for pinned layers. The browser accepts 4 MiB per tracking file and 20 MiB total. Exported film JSON must fit in 4 MiB, including repeated copies of embedded observations.

```sh
ironshot project package examples/bloodshot/pin.json -o board
ironshot project verify-package board
ironshot project still board/film.json --at 37 -o moved.png
```

The film embeds its observations and needs no original track file. The native importer caps a track at 64 MiB and the sum of embedded tracks at 128 MiB per document. For each shot the normalized pin stores `track`, `project_rate` and either `pictures` or the rational pairs `rate` and `in`. Ironshot reads external observations. Automatic tracking and authoring controls for new tracks are separate workflows.

## Check the results

Compare the [drawing](https://bherbruck.github.io/ironshot/compare/#pin/frame36) and [ribbon](https://bherbruck.github.io/ironshot/compare/#weave/frame24) with Bloodshot. Both projects use synthetic observations so the ground truth does not depend on a feature detector. The [sampler check](project-events.md#reproduce-the-sampler-checks) covers projected positions separately. The [integration tests](../tests/pins.rs) check rendering, loss policies, effect order and relocation. The [browser test](../web/tests/pins.mjs) opens the bundled studies, saves and restores both projects and imports their separate track files.

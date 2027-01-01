# Bloodshot v1 edits

Use the native CLI to open a supported [Bloodshot v1](https://github.com/anomalyco/bloodshot/tree/b3410cf13dd76f8be7ca1764714662fd9fe2e0d2/src/project) timeline. Ironshot translates it into the same Rust tracks as a [native film](film.md). The [browser](browser.md) can open a smaller subset with the original media files. Keep the source JSON for further edits in Bloodshot.

Try the [example edit](../examples/bloodshot/edit.json) from the repository root with FFmpeg and ffprobe on PATH. It combines two rendered CAD animations and an [OpenPBR still](openpbr.md) at 30000/1001 frames per second.

```sh
ironshot project validate examples/bloodshot/edit.json
ironshot project inspect examples/bloodshot/edit.json --at @finish
ironshot project still examples/bloodshot/edit.json --at @fan -o fan.png
ironshot project render examples/bloodshot/edit.json -o reel.mp4
ironshot project convert examples/bloodshot/edit.json -o film.json
ironshot --project film.json --at 90 --limit 30 -o frames
ironshot project package examples/bloodshot/edit.json -o bundle
ironshot project verify-package bundle
```

Use `--at 90`, `--at f90`, `--at 1.5s`, `--at 250ms` or `--at @name` on the project subcommands. Times round to the nearest frame. End frames are exclusive. `--set` overrides apply to the original JSON before translation. Converting rebases references without copying media. Use a [portable directory](project-package.md) to move the edit. The native film stores resolved marker positions and expands sequence patterns into filenames.

Start with [project init](project-init.md) to build a cut from files, then use [project apply](project-ops.md) to preview edits, write a new revision or restore an earlier one.

## Thin film

The [six-second coating study](../examples/bloodshot/coating.json) combines a [GPU render](gpu-iridescence.md) with an animated title, two material labels, a gradient and a path that tracks elapsed time. Open the [interactive model](https://bherbruck.github.io/ironshot/#coated) to inspect the assembly. [Edit the graphic layers in your browser](https://bherbruck.github.io/ironshot/#titles) or use the commands below.

```sh
ironshot project still examples/bloodshot/coating.json --at @explode -o detail.png
ironshot project render examples/bloodshot/coating.json -o coating.mp4
```

## Animated compositions

The [motion study](../examples/bloodshot/motion.json) moves three product shots along a Bézier curve. Each shot is a linked 24 fps project with its own placement and shadow. A 30000/1001 fps parent controls the position, tilt and size of each canvas. Try the same frame before and after moving the package.

[Edit the linked study in your browser](https://bherbruck.github.io/ironshot/#motion) or [open the original files](browser-compositions.md).

```sh
ironshot project inspect examples/bloodshot/motion.json --at @fan
ironshot project still examples/bloodshot/motion.json --at @fan -o fan.png
ironshot project package examples/bloodshot/motion.json -o motion
ironshot project verify-package motion
ironshot project still motion/film.json --at @fan -o moved.png
ironshot measure moved.png fan.png --max-mae 0
ironshot project render motion/film.json -o motion.mp4
```

Declare a linked picture source as `{"type":"comp","path":"fan.json"}` inside `media`. Paths in each child resolve beside that file. The parent clip’s `in` is in parent frames. After applying speed, Ironshot samples the child frame containing that time. During a parent exposure, transforms and effects can move while the sampled child picture stays fixed. The child applies its own shutter and retains alpha. Inspect an active composition for `comp_frame` and `comp_layers`.

Use up to four children at one nesting level with a total of 8,294,400 child canvas pixels. Mix sound in the parent. Converting or packaging embeds editable child tracks under `compositions` and rebases their media. Changes to the original child JSON affect live links and invalidate resumable renders. An exported native film keeps the version of those tracks present at conversion.

## Supported subset

- Version 1, even canvas dimensions from 16 through 7680, up to 32 megapixels and a one-million-frame timeline. Use an integer or a fraction string between 1 and 240 fps. Use shutter angles from 0 through 360 with 1 through 16 samples.
- Local PNG, JPEG, Radiance HDR, flat OpenEXR, supported [movies](plates.md) and audio files. The importer probes movie and sound streams with ffprobe. When duration metadata is available, it checks the source interval at the specified speed. A normal-speed movie can use a last partial frame. Use explicit `audio` and `video` switches to select streams. Solid generators accept constant sRGB `#RRGGBB` and `#RRGGBBAA` colors.
- Image and EXR sequences with a `files` array or `pattern` and `count`. Filenames may use a run of hashes, `%d` or zero padding such as `%04d`. The numeric origin can be negative. At most 100,000 files per sequence. Set `"clock":"pictures"` at speed 1 to count original sequence or movie pictures. Movie indexing probes up to one million presentation timestamps for frame selection. With the picture clock, sound runs in real time from `in` divided by the project rate, plus any 48 kHz sample offset. Seeking a picture may decode from the beginning. Time-based playback remains the default.
- Clips with `id`, `src`, `at`, `in`, `duration` and `track`. Tracks stack in ascending order. Clips on one track cannot overlap. Static opacity, pixel rectangles, contain, cover, stretch, [ten blend modes](blend-modes.md), gain in dB, fades and scalar speed are supported. Set `audio` to false for reverse playback or a freeze. Positive speed changes resample the audio and change its pitch.
- [Placement and transform curves](plate-transform.md), animated crop alignment and [18 clip effect types](bloodshot-effects.md), including keys, grading, masks and corner pinning.
- [Groups and track mattes](groups.md), [animated text and type on a path](bloodshot-text.md), [gradients, rounded solids and vector paths](bloodshot-generators.md). Generate editable layers from [SVG artwork](project-svg.md) and [timed captions](project-captions.md).
- [Speed ramps](ramps.md) and [clip gain automation and offsets](v1-audio.md). Check each guide for the supported combinations.
- Fixed markers and clip anchors with a signed frame offset relative to start or end.

## Sample source pictures and events

Use the [event study](project-events.md) to inspect source pictures, projected UV coordinates, visible margins and exact 48 kHz event positions. An event map can travel with a converted film, a native package or a portable browser edit.

```sh
ironshot project sample examples/bloodshot/events.json --clip assembly --events
ironshot project sample examples/bloodshot/motion.json --clip card1 --inside assembly --uv 0.2 0.7
```

## Limits

Unknown fields, unsupported generators, nested isolation and deeper compositions fail import. [Plane and surface pins](project-pins.md) work in the sampler, native films and browser playback. Complex folds and print finishes need wider comparison. Ironshot uses its own sampling, filtering, linear-light blending, text rasterization and audio mixer. Validation prepares the timeline without decoding every image or sound sample. Video and audio can still fail during rendering.

The [composition tests](../tests/compositions.rs) check frame mapping, direct seeks, reverse, hold, layering, relocation and cache invalidation. The [CLI tests](../tests/bloodshot.rs) exercise conversion, anchored markers, negative sequence origins, reverse and hold, rejected edits, a direct seek against a sequential decode, MP4 rate and a sample-counted WAV excerpt.

## Native fields

Use `"rate": [30000, 1001]` instead of integer `fps` for fractional rates. The native root can also carry `size`, `markers`, `shutter_samples` and `shutter_deg`. Explicit CLI dimensions and frame rates take precedence. The mixer computes each 48 kHz sample boundary independently.

Choose one of `plate`, `plate_files`, `composition` or `solid` for a picture layer. A solid is straight scene-linear RGBA in [0, 1]. Set `fit` to `stretch` for a full-frame color. An explicit file array starts at index zero. `plate_rate` overrides the source cadence using a numerator and denominator. `plate_rect` sets a normalized top-left rectangle [x, y, width, height] that clips the fitted image. `plate_keys` pairs local output frames with source seconds and must cover both endpoints. `plate_exposure` applies −32 through +32 stops before compositing.

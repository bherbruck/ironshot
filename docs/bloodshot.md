# Bloodshot v1 edits

Use the native CLI to open a supported [Bloodshot v1](https://github.com/anomalyco/bloodshot/tree/b3410cf13dd76f8be7ca1764714662fd9fe2e0d2/src/project) timeline. Ironshot translates it into the same Rust tracks as a [native film](film.md). The browser's film importer has a separate schema. Keep the source JSON for further edits in Bloodshot.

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

## Supported subset

- Version 1, even canvas dimensions from 16 through 7680, up to 32 megapixels and a one-million-frame timeline. Use an integer or a fraction string between 1 and 240 fps. Use shutter angles from 0 through 360 with 1 through 16 samples.
- Local PNG, JPEG, Radiance HDR, flat OpenEXR, supported [movies](plates.md) and audio files. The importer probes movie and sound streams with ffprobe. Use explicit `audio` and `video` switches to select streams. Solid generators accept constant sRGB `#RRGGBB` and `#RRGGBBAA` colors.
- Image and EXR sequences with a `files` array or `pattern` and `count`. Filenames may use a run of hashes, `%d` or zero padding such as `%04d`. The numeric origin can be negative. At most 100,000 files per sequence. Picture-clock addressing is available for sequences.
- Clips with `id`, `src`, `at`, `in`, `duration` and `track`. Tracks stack in ascending order. Clips on one track cannot overlap. Static opacity, pixel rectangles, contain, cover, stretch, normal blending, gain in dB, fades and scalar speed are supported. Set `audio` to false for reverse playback or a freeze. Positive speed changes resample the audio and change its pitch.
- Fixed markers and clip anchors with a signed frame offset relative to start or end.

## Limits

Unknown fields, effects, nonempty groups, nested compositions, unsupported generators, speed ramps and transform curves fail import. Ironshot uses its own sampling, filtering, linear-light blending and audio mixer. Cross-engine pixel and sample identity is unverified. Validation prepares the timeline without decoding every image or sound sample. Video and audio can still fail during rendering.

The [CLI tests](../tests/bloodshot.rs) exercise conversion, anchored markers, negative sequence origins, reverse and hold, rejected edits, a direct seek against a sequential decode, MP4 rate and a sample-counted WAV excerpt.

## Native fields

Use `"rate": [30000, 1001]` instead of integer `fps` for fractional rates. The native root can also carry `size`, `markers`, `shutter_samples` and `shutter_deg`. Explicit CLI dimensions and frame rates take precedence. The mixer computes each 48 kHz sample boundary independently.

Choose one of `plate`, `plate_files` or `solid` for a picture layer. A solid is straight scene-linear RGBA in [0, 1]. Set `fit` to `stretch` for a full-frame color. An explicit file array starts at index zero. `plate_rate` overrides the source cadence using a numerator and denominator. `plate_rect` sets a normalized top-left rectangle [x, y, width, height] that clips the fitted image. `plate_keys` pairs local output frames with source seconds and must cover both endpoints. `plate_exposure` applies −32 through +32 stops before compositing.

# Source-picture events

A CAD review cue can follow a bolt through an edit. Attach the cue to the
source picture that shows the bolt seated. The sampler reports every project
frame that displays that picture, even after a trim or [speed ramp](ramps.md).

[Event cues](../examples/bloodshot/events.json) reuses the 24 fps
[coupling movie](../examples/bloodshot/coupling.mp4) and the six-second ramp
from [Speed ramp](../examples/bloodshot/retime.json). Run these commands from
the repository root with FFmpeg and ffprobe available.

```sh
ironshot project inspect examples/bloodshot/events.json --at '@rush'
ironshot project still examples/bloodshot/events.json --at '@rush' -o alignment.png
ironshot project sample examples/bloodshot/events.json --clip assembly --events
```

`inspect` shows the source records under `events.assembly.events`, including
author metadata. Its `active` list describes the layers at the requested
frame. Use `sample` for resolved hits.

[Open the browser study](https://bherbruck.github.io/ironshot/#events),
expand the cue list, filter by ID, tag or kind and select an occurrence
to seek to its frame.

## Reading the result

The full sample covers frames 0 through 143. These values were checked with
Bloodshot 0.1.2 using `bloodshot project sample examples/bloodshot/events.json --clip assembly --events`.

| Event ID | Source picture | Project frames | Absolute `sample_48k` |
|---|---:|---:|---:|
| `spacer` | 6 | 12, 13 | 24500, 26500 |
| `align` | 31 | 48 | 96096 |
| `touch` | 59 | skipped | — |
| `seat` | 60 | 66 | 131952 |
| `bore` | 72 | 72 | 145000 |
| `release` | 87 | 80 | 160240 |
| `clear` | 138 | 132, 133 | 264000, 266000 |

The ramp slows down at each end and reaches 2× in the middle. Seven cues
produce eight hits. At half speed a picture can persist for two project
frames. At frames 65 and 66 the sampled picture jumps from 58 to 60, so
`trimmed_out` contains `"touch"`. The sampler never moves a skipped cue to a
nearby picture.

Try the same contact check at normal speed. The second command overrides
the ramp only for this invocation.

```sh
ironshot project sample examples/bloodshot/events.json --clip assembly --event-kind contact --from 65 --to 67
ironshot project sample examples/bloodshot/events.json --clip assembly --event-kind contact --from 58 --to 61 --set 'clips.1.ramp.keys=[{"at":0,"speed":"1"},{"at":144,"speed":"1"}]'
```

Now both contacts appear. `touch` lands on frame 59 at sample 118000 and
`seat` on frame 60 at sample 119952. The highlight, crosshairs and progress
ticks in the movie are ordinary graphic clips authored for the original
timeline. Update those graphics and the project markers separately when
changing the edit. The cue list and sample results follow the picture clock.

## Projecting a cue

A source event lives under the **media ID**. The `--clip` argument selects a
particular use of that media. Both IDs happen to be `assembly` in this study.
Here is the alignment event in its v1 map.

```json
{
  "events": {
    "assembly": [
      {
        "id": "align",
        "kind": "alignment",
        "picture": 31,
        "sample_offset": 96,
        "tags": ["bolts", "assembly"],
        "uv_ppm": [494000, 437500],
        "meta": { "label": "Bolt alignment", "count": 6 }
      }
    ]
  }
}
```

Divide the integer UV coordinates by one million and pass the result
explicitly to project the point from the top-left of the source.

```sh
ironshot project sample examples/bloodshot/events.json --clip assembly --event-id align --from 48 --to 49 --uv 0.494 0.4375
```

Read each row using the returned `columns`. At frame 48 the reference row is
`[48,31,1291666666,678.624,238.5,"ok",-236.0]`. The movie presents picture
31 at 1,291,666,666 ns. The bolt projects to (678.624, 238.5) output pixels.
The negative margin means that the movie alone leaves part of the canvas
uncovered. Other layers provide the left panel. Coverage is geometric and
ignores opacity, masks, lighting and occlusion.

## Timing and limits

- `project sample` reads Bloodshot v1 visual clips. Event sampling requires
  a movie or image sequence. For a linked project, select the outer clip
  with `--clip` and the child layer with `--inside`. Keep the requested range
  inside the outer clip and sample at most 16,384 frames per call.
- `--from` is inclusive and `--to` is exclusive. The range and `--step`
  determine which frames count. `occurrence` starts at zero within that
  selection. An ID in `trimmed_out` may simply fall outside the window or
  between steps. Sample every frame for a complete cue list.
- `--event-kind` and `--event-id` enable events and combine as filters.
  `--picture` filters the displayed rows only. Use the event ID to narrow
  the hits. Hits are ordered by project frame, sample and ID.
- `sample_48k` counts from the start of the project. At 24 fps one frame
  spans 2,000 samples. A nonzero signed `sample_offset` takes precedence
  over `sub_frame_ppm`. For `seat`, 66 × 2,000 − 48 gives 131952. Otherwise
  the fractional position is measured in millionths of the displayed
  frame, rounded to the nearest sample. Reverse playback mirrors nonzero
  fractions. The study has no audio track. Events alone produce no sound.
- Each media item accepts up to 10,000 events with a unique `id`, printable
  `kind` and zero-based `picture`. A sequence may supply its events inline
  instead of in the top-level map. A sequence's `frame_origin` changes the
  reported `source_frame` label while picture indexing still starts at zero.
- Tags, `intensity_ppm`, `uv_ppm` and `world_pos_mm` pass through to hits.
  Flat `meta` values stay with the source. The study uses hand-placed UV
  points, editorial intensity values and a bore-centered local origin.
  These annotations provide review context. They cannot establish physical
  contact, fastener torque or part tolerances.

## Reproduce the sampler checks

Use [check_samples.py](../scripts/check_samples.py) with the original Bloodshot 0.1.2 executable and the Ironshot CLI. Run from the repository root with FFmpeg, ffprobe and Python 3. The reference file can move between hosts.

```sh
python3 scripts/check_samples.py bloodshot --record sample-reference.json
python3 scripts/check_samples.py ironshot --check sample-reference.json
```

The 20 cases use 1,572 sample rows across the assembly, edit, coating, shutter, retiming and event projects. They cover picture filters, event filters, nested composition clocks, UV projection, rotation, crop margins and stepped or marker-bounded ranges. The runs matched all integer positions, timestamps, event hits, skipped IDs and revision hashes. The maximum absolute difference in floating-point coordinates was below 0.000000000001 pixels. The checker requires exact metadata and integers and allows 0.000001 absolute difference for projection values.

At frame 48 the default Windows and Linux fonts produced a mean absolute RGB difference of 4.716 out of 255. With explicit DejaVu fonts in the Ironshot render the mean fell to 0.868. The largest channel difference was 195 on the text. To repeat the matched-font check, copy the [bundled fonts](../web/fonts) next to a copy of the project. Set the text sources' `font` fields to `DejaVuSans.ttf`, `DejaVuSansMono.ttf` or `DejaVuSans-Bold.ttf` and remove `weight` on bold sources.

## Scope

The CLI samples Bloodshot v1 projects. One child composition can be selected by passing the parent clip to `--clip` and the child clip to `--inside`. The Rust library exposes `ironshot::events::validate` and `resolve` with the `import` feature. Inputs are source events and sampled rows. The output includes repeated encounters, signed sample offsets and skipped event IDs.

The sampler can read selected plane and surface tracking files. Tracking pins remain outside rendered v1 playback. Malformed tracking data and arbitrary surface deformations have less test coverage than ordinary movie and sequence sampling.

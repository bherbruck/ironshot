# Blend modes for picture clips

Set `blend` on a picture clip in either a Bloodshot v1 document or a native
`--project` file. Clips default to `normal`. The parser accepts the exact
lowercase names below. Audio gain, time remapping and sound fades are independent.

For example, this native project adds a reflection pass to the built-in
bearing, then masks the entire picture with a logo. The two files must exist
beside the JSON file. Use a logo PNG with transparent areas.

```json
{
  "tracks": [
    [{"start": 0, "end": 96}],
    [{"plate": "reflection.exr", "start": 0, "end": 96, "blend": "add", "opacity": 0.4}],
    [{"plate": "logo.png", "start": 0, "end": 96, "blend": "matte", "fade_in": 12}]
  ]
}
```

Export frame 24 with `ironshot --project edit.json --at 24 -o check.png`.
See [plates](plates.md) for placement and sequence timing. For a Rust timeline,
set the mode before pushing the clip onto its track.

```rust
use ironshot::edit::{BlendMode, Clip, Track};
use std::time::Duration;

let mut reflection = Clip::new(1, Duration::ZERO..Duration::from_secs(4));
reflection.blend = BlendMode::Add;
reflection.opacity = 0.4;
let mut overlay = Track::default();
overlay.push(reflection)?;
```

## What each mode does

The backdrop is the combined picture on all lower tracks. Here `b` and `s`
are the straight scene-linear backdrop and source channels in their overlap.

| Name | Result |
| --- | --- |
| `normal` | Use the source channel. |
| `multiply` | Multiply `b * s`. White is neutral. |
| `screen` | Combine highlights with `1 - (1 - b) * (1 - s)`. |
| `overlay` | Multiply by `2 * s` when `b <= 0.5`, otherwise use `1 - 2 * (1 - b) * (1 - s)`. |
| `add` | Sum the channels and retain HDR values. |
| `difference` | Use the absolute channel difference. |
| `soft_light` | Darken below 50% source gray and lighten above it using the standard soft-light curve. |
| `darken` | Choose the smaller channel. |
| `lighten` | Choose the larger channel. |
| `matte` | Multiply backdrop alpha by the source alpha at full opacity. Ignore source RGB. |

Only `screen`, `overlay` and `soft_light` clamp the overlap inputs to
`[0, 1]`. The source-only region keeps its full linear range. The display
transform runs once after the stack has been composited.

## Alpha and transitions

The nine color modes use the Bloodshot layer equations. For effective source
alpha `a` (including clip opacity and fades) and backdrop alpha `d`, output
alpha is `a + d * (1 - a)`. The compositor weights the source-only, overlap
and backdrop-only colors by `a * (1 - d)`, `a * d` and `d * (1 - a)`,
then divides by output alpha to store straight RGB. Frame alpha has eight
bits of precision. Ironshot applies these layer rules to every picture source.
Bloodshot's separate associated-alpha EXR renderer treats `add` as emission and
`multiply` as a shadow catcher, preserving backdrop alpha. Those passes can
differ on partially transparent backdrops.

A matte with opacity `w` and source alpha `m` retains a fraction
`1 - w * (1 - m)` of backdrop alpha. An opaque matte keeps everything, a
transparent matte clears the picture, and zero opacity disables the matte.
It never paints a color or introduces geometry. Remaining pixels keep their
original picking data. Fully cleared pixels have no pick.

During an overlap, each clip blends independently against the same backdrop.
Dissolves interpolate the resulting premultiplied colors and alpha. A wipe
chooses the appropriate clip per column, and a dip to black reaches opaque
black at its midpoint. The more visible picture source supplies picking data,
with the incoming clip winning a tie.

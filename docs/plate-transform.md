# Animating a plate

Bloodshot v1 picture clips accept `transform` and `fit_align`. You can pan
across a large source behind a stationary crop, move the resulting crop across
the canvas, or combine both operations. The same controls work on native
Ironshot plate tracks.

## A moving product card

Save this as `card.json`. It uses two solid colors and needs no source files.

```json
{
  "version": 1,
  "size": [960, 540],
  "rate": "24/1",
  "media": {
    "background": {"type": "solid", "color": "#142D36"},
    "card": {"type": "solid", "color": "#FF7246"}
  },
  "clips": [
    {
      "id": "back", "src": "background", "track": 0,
      "at": 0, "in": 0, "duration": 72
    },
    {
      "id": "front", "src": "card", "track": 1,
      "at": 12, "in": 0, "duration": 60,
      "rect": [320, 180, 320, 180],
      "transform": {
        "tx": [
          {"at": 0, "value": -380, "ease": "bezier", "bezier": [0.22, 0.9, 0.3, 1]},
          {"at": 32, "value": 0}
        ],
        "rotation": [
          {"at": 0, "value": -24, "ease": "smooth"},
          {"at": 32, "value": 8}
        ],
        "opacity": [{"at": 0, "value": 0}, {"at": 8, "value": 1}]
      }
    }
  ]
}
```

```sh
ironshot project validate card.json
ironshot --project card.json --at 28 -o card.png
ironshot --project card.json -o frames
```

At project frame 28 the card is at local frame 16, halfway through its
32-frame rotation. The opacity ramp finished eight frames ago. An output
size override such as `--width 480 --height 270` keeps the translation and
anchor coordinates in the original 960 by 540 project space.

## Transform order and units

Ironshot fits the image into the clip rectangle and crops it. It scales the
fitted result around the anchor, rotates it about the same anchor, then
translates it. Coordinates start at the top left. X grows right and Y grows
down. Without a rectangle the plate uses the canvas.

| Channel | Default | Allowed values |
| --- | --- | --- |
| `tx`, `ty` | 0 | -1,000,000 to 1,000,000 project pixels |
| `anchor_x`, `anchor_y` | Rectangle center | -1,000,000 to 1,000,000 absolute project pixels |
| `scale_x`, `scale_y` | 1 | -128 to 128 |
| `rotation` | 0 | -360,000 to 360,000 clockwise degrees |
| `opacity` | 1 | 0 to 1, multiplied by clip opacity |

Negative scale mirrors an axis. Magnitudes below 0.001 are raised to 0.001
to keep the inverse finite. Zero uses the positive direction. Rotation
interpolates the authored angle, so 0 to 720 makes two complete turns.

## Panning within the crop

On an image, sequence, video or composition, `fit_align` is an X,Y pair.
Both axes default to 0.5. Zero aligns left or top and one aligns right or
bottom. With `contain`, use constant values to distribute the empty margins.
With `cover`, either axis can be animated to reveal different parts of the
source. Only an axis with excess image area moves. Stretch and generated
solids do not accept explicit alignment.

For a wide image in a square crop, add these fields to its picture clip.

```json
{
  "fit": "cover",
  "fit_align": [
    [{"at": 0, "value": 0, "ease": "smooth"}, {"at": 48, "value": 1}],
    0.5
  ]
}
```

## Keyframes

Each transform channel takes a number or an array of 1 to 65,536 key
objects. The same format applies to animated alignment axes. Each key
requires an integer `at` and a numeric `value`. Keys must be strictly
increasing. Frames use the clip's local project clock independently of
source speed, reverse playback or a freeze. Signed keys can extend before
or beyond the visible clip. Values hold outside the keyed interval.

The left key controls the interval to the next key.

- `linear` is the default.
- `hold` retains the value until the next key.
- `smooth` eases both ends with cubic smoothstep.
- `bezier` requires `bezier: [x1, y1, x2, y2]` with all four values in
  0 through 1. X represents elapsed time and Y represents progress.

An optional `audio_range` object with numeric `quiet` and `loud` values is
accepted on the first key for compatibility with precomputed audio-driven
curves. Rendering reads the authored values and performs no live audio
analysis. Placement uses continuous pixel coordinates and bilinear image
sampling. Edge rounding can differ from Bloodshot's platform renderers.

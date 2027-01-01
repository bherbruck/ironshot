# Bloodshot v1 gradients, solids and paths

Use generated media for backgrounds, rounded cards, SVG-style paths and animated outlines. A project can contain these layers without any external files. Save this example as `dial.json` and run `ironshot project still dial.json --at 12 -o dial.png`.

```json
{
  "version": 1,
  "rate": "24",
  "size": [640, 360],
  "media": {
    "sky": {
      "type": "gradient", "from": "#20324C", "to": "#080E18", "angle": 70
    },
    "plate": {
      "type": "solid", "color": "#405775", "alpha": 0.45, "radius": 36
    },
    "gauge": {
      "type": "path", "viewbox": [320, 160],
      "stroke": "#89F8DB", "stroke_width": 14,
      "commands": [["M", 20, 140], ["C", 20, -20, 300, -20, 300, 140]],
      "trim_end": [{"at": 0, "value": 0, "ease": "smooth"}, {"at": 23, "value": 100}]
    }
  },
  "clips": [
    {"id": "bg", "src": "sky", "track": 0, "at": 0, "in": 0, "duration": 24},
    {"id": "card", "src": "plate", "track": 1, "at": 0, "in": 0, "duration": 24, "rect": [100, 60, 440, 240]},
    {"id": "arc", "src": "gauge", "track": 2, "at": 0, "in": 0, "duration": 24, "rect": [120, 80, 400, 200]}
  ]
}
```

## Paint and placement

Colors use sRGB `#RRGGBB` or `#RRGGBBAA`. Solid and gradient `alpha` values multiply the color alpha. Solid defaults to white. A corner radius in project pixels is clamped to half the shorter side. The accepted range is 0 through 7680.

Gradient angles start at zero pointing right and increase clockwise. The angle can range from −360000 to 360000 degrees. The ramp spans the projection of the entire clip rectangle onto the direction vector. Its two stops interpolate in premultiplied linear light, so a fully transparent stop contributes no tint.

A path uses absolute `M x y`, `L x y`, `C x1 y1 x2 y2 x y` and `Z` commands. Its `viewbox` fits uniformly and centers in the clip rectangle. The stroke scales with the viewbox and can extend beyond the rectangle. Fill uses nonzero winding. Close every filled contour and reverse the winding of a hole. A visible stroke requires a positive `stroke_width`. Use a separate layer for a translucent stroke over a fill.

## Animation

`trim_start` and `trim_end` accept constants or keyed percentages from 0 to 100. They bound a single interval of arc length across all contours in command order. Reversing the bounds produces the same stroke. Equal bounds hide the stroke without changing the fill. Cubic trim points use numerical arc length integration and subdivision of the original curve.

For a moving path, replace `commands` with a list of objects containing `at` and `value`. Each value is a complete command list with the same opcodes in order. The coordinates interpolate linearly in source frames, including the clip in-point and speed, and hold at the endpoints. Trim follows the interpolated geometry. Animated paths use a single paint. Animated fills require a single closed polygon that stays strictly convex between poses.

## Limits and rendering differences

- Use 1–256 commands, at most 64 contours and 384 stroke primitives. A cubic costs six primitives. Coordinates must fit ±65536 before and after fitting. Viewbox dimensions range from 1 to 65536. Fitted stroke width is limited to 512 project pixels.
- Use 2–16 animated poses with at most 1024 commands total, and at most 4096 keys per trim control.
- The CPU renderer draws antialiased coverage masks with tiny-skia, retaining linear RGB in the compositor. Round joins, caps, curved edges and fractional positions can differ from the upstream renderer. The CPU renderer does not impose the upstream GPU's aggregate triangle upload limits.

# Bloodshot v1 text plates

Use a text source to add a part number, dimension label or animated title to
a plate. The clip rectangle sets the layout space. Text is clipped at its
edges. A clip transform moves the result together with that rectangle.

## Reveal a label

Save this project as `label.json`. The range selector progressively releases
letters from a downward offset and zero opacity. The background and label
are ordinary v1 clips.

```json
{
  "version": 1,
  "size": [960, 540],
  "rate": "24",
  "media": {
    "base": {"type": "solid", "color": "#112D37"},
    "label": {
      "type": "text",
      "text": "AXIAL LOAD",
      "size": 96,
      "weight": "semibold",
      "color": "#F4EAD0",
      "tracking_em": 0.04,
      "animator": {
        "ty": 30,
        "opacity": 0,
        "selector": {
          "basis": "characters_excluding_spaces",
          "shape": "ramp_up",
          "end": 0.45,
          "offset": [
            {"at": 0, "value": -0.45, "ease": "smooth"},
            {"at": 24, "value": 1}
          ]
        }
      }
    }
  },
  "clips": [
    {"id": "ground", "src": "base", "track": 0, "at": 0, "in": 0, "duration": 48},
    {"id": "type", "src": "label", "track": 1, "at": 0, "in": 0, "duration": 48,
     "rect": [64, 168, 832, 204]}
  ]
}
```

```sh
ironshot project validate label.json
ironshot project still label.json --at f12 -o halfway.png
ironshot --project label.json -o frames
```

## Type and layout

- Supply up to 2,048 UTF-8 bytes of nonblank text and at most 16 lines.
  Use explicit LF breaks. Text does not automatically wrap.
- `size` defaults to 64 project pixels and accepts 6 through 1024.
  `line_height` sets the baseline step in pixels, from 1 through 7680.
  The default is 16/13 times the font size.
- `align` accepts `left`, `center` or `right` for each line. `valign` accepts
  `top`, `center` or `bottom` for the block. Both default to `center`.
  Alignment uses shaped advances and font metrics. A short single-line
  rectangle centers the baseline within the available height.
- `color` is sRGB hex in `#RRGGBB` or `#RRGGBBAA` format. The optional
  `alpha` from 0 to 1 multiplies the color alpha. Coverage enters the
  compositor as premultiplied linear light.
- `font` defaults to `system`. It accepts `light`, `regular`, `medium`,
  `semibold` and `bold` via `weight`. The `mono` and `tabular` choices use
  regular weight. Tabular text requests fixed-width numerals and disables
  kerning. Available weights and script coverage depend on the local fonts.

For repeatable results, supply a local outline font, e.g.
`"font": "fonts/Inter-Regular.ttf"`. The path is relative to the project.
Omit `weight` when using a file. Optional `font_sha256` checks a lowercase
SHA-256 digest of that file. The renderer selects face zero. It uses local
files and never downloads fonts. Built-in choices prefer Segoe UI and
Consolas on Windows, DejaVu on Linux and Arial and Courier New on macOS.

## Animated type

Use a single line for nonzero `tracking_em` or an `animator`. Tracking adds
-1 to 1 em between shaped clusters across the entire line. Each animator
sets one or more of `tx`, `ty`, `scale_x`, `scale_y`, `rotation` and
`opacity`. Translation uses pixels. Rotation is clockwise in degrees around
each cluster's baseline midpoint. Opacity multiplies the ink alpha.

The optional selector defaults to the whole line. Choose `characters`,
`characters_excluding_spaces` or `words` as its `basis`. The selector uses
source order, including for right-to-left runs. Set `start` and `end` in
0 through 1 with start strictly less than end. The `offset` shifts both
boundaries by -1 through 1 whole lines. The `amount` scales the result by
0 through 1.

| Shape | Effect |
| --- | --- |
| `square` | Fraction of each cell covered by the range |
| `ramp_up`, `ramp_down` | Linear change across the range with constant ends |
| `triangle` | Linear rise and fall around the midpoint |
| `round` | Semicircular profile |
| `smooth` | Raised cosine profile |

Tracking, animator channels, offset and amount support numbers and the
[keyframe format](plate-transform.md#keyframes). Generator time starts at
the clip's `in` frame and advances with source speed.

## Follow a curve

This title slides 240 pixels along a cubic guide while the guide bends.
Save it as `arc.json` and run
`ironshot project still arc.json --at f12 -o arc.png`. Only the title needs
a clip. Add a separate clip for the guide if its stroke should appear too.

```json
{
  "version": 1,
  "rate": "24",
  "size": [960, 540],
  "media": {
    "arc": {
      "type": "path",
      "viewbox": [960, 540],
      "stroke": "#29A998",
      "stroke_width": 2,
      "commands": [
        {"at": 0,  "value": [["M", 50, 340], ["C", 300, 105, 660, 105, 910, 340]]},
        {"at": 48, "value": [["M", 50, 210], ["C", 300, 430, 660, 430, 910, 210]]}
      ]
    },
    "title": {
      "type": "text",
      "text": "ROTOR 02",
      "size": 64,
      "tracking_em": 0.06,
      "text_path": "arc",
      "path_offset": [{"at": 0, "value": -120}, {"at": 24, "value": 120}],
      "path_progress": [
        {"at": 0, "value": 0, "ease": "smooth"},
        {"at": 24, "value": 100}
      ]
    }
  },
  "clips": [
    {"id": "label", "src": "title", "track": 0, "at": 0, "in": 0, "duration": 25}
  ]
}
```

- `text_path` names a path media source. Its viewbox is fitted uniformly
  and centered inside the text rectangle. The baseline follows the full
  contour regardless of the guide's paint, trim or clip transforms.
- Use one line of text and one open contour beginning with `M` and continuing
  with nonzero `L` or `C` segments. A fixed guide takes a single command
  array. For animated guides, the command sequence must match across poses.
  Each control point or line endpoint advances rightward by at least 1/16
  fitted pixel, within 45 degrees of horizontal.
- Each cluster's baseline midpoint follows the tangent. The glyph keeps
  its shape. Animator translations move along that local tangent and normal.
  `align` selects the start, center or end of the arc. The guide sets the
  baseline, so `valign` has no effect.
- `path_offset` adds signed project pixels along the curve after alignment.
  It defaults to 0 and accepts -65536 through 65536. Leave enough space
  for the widest tracked line and both offset extremes, even between
  morph poses or outside the clip's time range. Rendering rejects overflow.
- `path_progress` maps 0 through 100 percent onto the time between the
  first and last guide keys. Omit it to follow the source clock directly.
  This property requires an animated guide. Both controls accept constants
  or keyframes, with up to 4096 progress keys and 65536 offset keys.

## Compatibility

Rustybuzz shapes Unicode runs and tiny-skia rasterizes the resulting
outlines. Clusters can contain multiple code points. Ligature segmentation,
missing glyphs, hinting and edge coverage can vary between platforms.
Named PostScript font lookup and color emoji are unsupported. Guide arc
lengths are integrated numerically. Layout can differ slightly at cusps
and corners or when the line barely fits the available arc.

A reference check against Bloodshot v1 used the same DejaVu Sans file for
both renderers. With `Hello` at 64 pixels on a 300 by 120 transparent plate,
both measured a 162.21875-pixel advance and covered pixels from (75, 33)
through (227, 82). Mean absolute alpha error was 1.24 on a 0 to 255 scale.
A second case with 0.12 em tracking, an opacity ramp, vertical motion and
rotation had 1.29 mean absolute alpha error. Other fonts and backends can
produce different results.

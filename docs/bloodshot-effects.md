# Bloodshot clip effects

The native CPU compositor reads the `effects` array on a Bloodshot v1
picture clip. It runs at most 16 effects in array order. Each effect sees
the result of the preceding one, including changes to coverage. The same
array works on a native plate clip. Effects run on the fitted layer before
its [transform](plate-transform.md). A frame, key or shadow moves with
the image. The transform's opacity multiplies the resulting coverage.

For example, this stack keys a green background, contracts the edge, then
brightens the subject over the first 24 frames and adds a shadow.

```json
{
  "effects": [
    { "type": "chroma_key", "screen": [0, 1, 0], "tolerance": 0.08, "spill": 0.7 },
    { "type": "matte_cleanup", "choke": 1, "feather": 2 },
    { "type": "grade", "stops": [
      { "at": 0, "value": -1, "ease": "smooth" },
      { "at": 24, "value": 0 }
    ] },
    { "type": "drop_shadow", "radius": 16, "dy": 8, "opacity": 0.6 }
  ]
}
```

## Supported types

| Type | Controls and behavior |
| --- | --- |
| `invert` | Invert RGB around 1 and preserve coverage. |
| `lut` | Apply a 3D color cube selected by `src` with animated `strength`. The required `space` is either `linear` or `srgb`. |
| `light_wrap` | Gather exposed backdrop light around a foreground edge. Controls include `strength`, `radius`, `edge_width`, `bias`, `only_lighten` and `matte`. |
| `grade` | Exposure in `stops`, Bradford white balance from `kelvin` and `tint`, RGB `lift`, `gamma`, `gain`, then `contrast` around `pivot`, Oklab `saturation` and `mix`. Signed HDR is supported. |
| `hsl_secondary` | Circular hue window with `center`, `radius`, `feather`, saturation and EV limits, optional `invert` or `matte`. Adjust `hue`, `saturation`, `stops` and `mix`. |
| `chroma_key` | RGB `screen`, `tolerance`, `feather`, `spill`, `strength` and opaque `matte` preview. |
| `luma_key` | Remove luminance near `level` using `tolerance`, `feather` and `strength`. Optional opaque `matte` preview. |
| `matte_cleanup` | Positive `choke` shrinks coverage, negative spreads it. `feather` and `edge_protection` smooth the result. |
| `mask` | `ellipse` or `rounded_box` with required `center_x`, `center_y`, `half_width`, `half_height`. Supports `angle`, `radius`, `expansion`, `feather`, `outer_feather`, `invert`, `opacity`. |
| `frame` | Round a `rect` with `radius`, `border_width` and `border`. Shadow controls are `shadow_alpha`, `shadow_dx`, `shadow_dy`, `shadow_softness`. |
| `corner_pin` | Project `src` to four strictly convex `corners` in top-left, top-right, bottom-right, bottom-left order. |
| `blur` | Separable Gaussian blur with required `radius` and optional `edge`. |
| `directional_blur` | Integrate along `length` and `angle` with shutter `bias` and optional `edge`. |
| `drop_shadow` | Spread, blur and translate the silhouette using `spread`, `radius`, `dx`, `dy`, `tint`, `opacity` and `shadow_only`. |
| `glow` | Multi-scale highlight bloom with `threshold`, `knee`, `tint`, `radius`, `decay`, `intensity`, `alpha_falloff`, `mix`. |
| `film_grain` | Seeded luma and opponent-color grain with `amount`, `luma`, `chroma`, `size`, `coarse`, `shadows`, `highlights`, `response` and `seed`. |
| `fractal_noise` | A grayscale field with `scale_x`, `scale_y`, `evolution`, `seed`, `octaves` and `amount`. |
| `turbulent_displace` | The same field controls with `dx`, `dy`, `edge` and an optional axis-based strength `ramp`. |

## Color cubes and backdrop light

Declare the local `.cube` file as a media item, such as
`"look": "grades/warm.cube"`. Use the media ID as the LUT source.
The following clip fragment brings in the look over 12 frames, then lets
the lower tracks illuminate the edges of the graded subject.

```json
{
  "effects": [
    {
      "type": "lut",
      "src": "look",
      "space": "srgb",
      "strength": [
        { "at": 0, "value": 0 },
        { "at": 12, "value": 1 }
      ]
    },
    {
      "type": "light_wrap",
      "strength": 0.75,
      "radius": 24,
      "edge_width": 12,
      "only_lighten": true
    }
  ]
}
```

The native project loader accepts up to four distinct local LUT files,
each at most 12 MiB. The cube uses red-fastest samples and tetrahedral
interpolation. Tables must be three-dimensional with 2–65 samples per edge, a minimum
domain width of 0.0000001 per channel and all bounds and samples in
−65504…65504. The `srgb` option encodes straight linear RGB, samples and
mixes in sRGB, then decodes the mixture. This preserves the difference
between a halfway sRGB fade and a halfway linear fade. Alpha is unchanged.

Light wrap samples the current composite through the foreground pose.
Only the visible portion of the background contributes. Background
opacity scales the donated energy. `radius` controls the donor area,
`edge_width` controls how far the light travels inward and positive
`bias` strengthens the soft tail. Both widths are limited to 64 pixels.
By default each channel can only brighten. Set `only_lighten` to false
to allow darkening, or `matte` to true to preview transfer weight on the
original foreground coverage. Apply keying or masking before light wrap
to expose the backdrop outside the intended silhouette.

## Coordinates and animation

The origin is the top-left of the authored canvas. Angles are in degrees.
Rectangles use `[x, y, width, height]` and default to the fitted clip
rectangle. Position and size controls follow output scaling. Circular
kernel sizes use the geometric mean of the two scale factors. Edge modes
are `clamp` (default) and `transparent`. Color controls take straight
scene-linear values. The stack uses floating-point premultiplied samples
for filtering, with straight color for grading. Alpha is rounded to a
byte at the frame boundary.

Animated scalar controls take ordered arrays of `at` and `value` keys
in local clip frames. Easing belongs to the outgoing segment and accepts
`linear`, `hold`, `smooth` or `bezier` with a `bezier` array of four
unit-interval coordinates. Values outside the keyed interval hold their
nearest endpoint. Trimming can leave negative key times. The secondary
selector allows boolean hold keys for `invert` and `matte`. Light wrap
also accepts boolean hold keys for `only_lighten` and `matte`. Colors,
vectors, seeds, octave counts, glow threshold and knee, and displacement
ramp settings are static. First-key `audio_range` metadata is validated
and the authored values drive playback.

## Limits

These are Rust implementations of the controls. White-balance tint,
broad Gaussian reconstruction, corner-pin edge sampling, shadow clipping
at the canvas edge and floating-point rounding can differ from Bloodshot.
Grain uses the integer local clip frame. Output-space kernel limits are
250 px Gaussian radius, 160 px directional length, 12 px morphology and
8 px matte feather. Unbound LUT sources, unknown types and unrecognized
parameters produce an error before the stack modifies the frame.

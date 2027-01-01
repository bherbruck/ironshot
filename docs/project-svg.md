# SVG artwork in a Bloodshot v1 timeline

Use `ironshot project svg` to turn a local SVG icon into editable vector
layers. The command prints a JSON plan by default. It leaves the project
and artwork intact. For example, place an icon on an existing cut for one
second, starting at the `title` marker.

```sh
ironshot project svg cut.json --input icon.svg --prefix badge --at @title --duration 1s --track 4 --scale 2 --offset 32 16
```

The plan includes a revision guard, spatial groups, a generated path for each
painted element and clip placements. Use `--emit-ops` to inspect and apply
just the operation list.

```sh
ironshot project svg cut.json --input icon.svg --prefix badge --track 4 --emit-ops > icon-ops.json
ironshot project apply cut.json --ops icon-ops.json --out with-icon.json
ironshot project still with-icon.json --at 0 --out with-icon.png
```

To perform both steps in one invocation, provide a new filename with
`--out`. An empty timeline needs an explicit duration.

```sh
ironshot project svg empty.json --input icon.svg --duration 60 --out icon-cut.json
```

| Option | Meaning |
| --- | --- |
| `--input FILE` | A local UTF-8 SVG with the standard SVG namespace and a four-number `viewBox`. |
| `--at POSITION` | Start frame, elapsed time or marker. Defaults to frame zero. |
| `--duration LENGTH` | Frames or elapsed time. Defaults to the remainder of the current cut. |
| `--track INDEX` | First consecutive layer track. Defaults to 1. Overlapping clips are rejected. |
| `--prefix ID` | Up to 48 ASCII letters, digits, dots, dashes or underscores. Defaults to `svg`. |
| `--scale FACTOR`, `--offset X Y` | Uniform pixel scale from 1/128 through 128 and the canvas location of the scaled viewBox's top-left corner. |
| `--json` | Accepted for compatibility. All replies use JSON. |

The first path under prefix `badge` has clip ID `badge.p001` and media ID
`badge.p001.path`. Its commands use absolute `M`, `L`, `C` and `Z` rows.
A parent group preserves the placement, and nested groups preserve SVG
transforms. No external SVG is needed to render the saved project.

## Artwork limits

- Use `path`, `rect` (including circular corners), `circle` and `g`.
  Relative commands, horizontal and vertical segments, smooth curves and
  quadratics are normalized. Convert elliptical arcs and text to cubic paths first.
- Use solid colors, `currentColor`, inherited presentation attributes or
  inline paint styles. Fills use nonzero winding. Open strokes need round caps
  and joined strokes need round joins. Put a translucent stroke over a fill
  in a separate layer.
- Use translations, rotations and positive uniform scales. Group opacity
  requires a single painted descendant. The complete artwork must fit both
  the viewport and the layer canvas. Gradients, filters, clip paths, scripts,
  external resources and style sheets are unsupported.
- Limits are 128 KiB, 128 XML elements, 16 levels, 64 generated groups
  including the placement group, 64 paths, 256 commands per path and
  4,096 total commands.

The plan reports editable geometry counts. Bloodshot's internal triangle,
particle and renderer allocation estimates are omitted. `--out` and
`project apply` validate the compiled result before saving.

# Building solids from nested contours

Use `ironshot::geometry::Profile` to turn an unordered list of closed XY paths into one mesh or several independently movable parts. Run the twin-bore plate example from the repository root with a fresh output path.

```sh
cargo run --release --no-default-features --example nested_profiles -- plate.ppm
```

The [example](../examples/nested_profiles.rs) builds a 140 × 78 mm mounting plate, two races, two sleeves and two loose washers. Its 20 loops describe seven separate parts, including shaft bores inside sleeves that sit inside hollow races. The CPU rasterizer writes a 1120 × 640 binary PPM. Omit the output path to run the checks without writing a file.

The polygonal paths measure **1,799.44 mm** around all boundaries. Extruding the entire sketch to 8 mm gives **74,988.80 mm³** of stock before machining. The finished preview varies heights and bevels by component. Measurements refer to the supplied line segments, including the 64-sided approximations of circular bores.

## Classifying the sketch

Each successive boundary toggles material. Depth 0 encloses solid material, depth 1 encloses a void, depth 2 adds an island and depth 3 cuts into that island. Paths may arrive in either winding, with an optional closing vertex. The order of paths determines their IDs. A constrained Delaunay triangulation and a traversal across its faces recover the hierarchy even for deeply nested and concave boundaries.

```rust
use ironshot::geometry::{ExtrudeOptions, Profile, rounded_rectangle, validate_solid};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let frame = rounded_rectangle(10., 10., 0., 0)?;
    let opening = rounded_rectangle(8., 8., 0., 0)?;
    let insert = rounded_rectangle(6., 6., 0., 0)?;
    let bore = rounded_rectangle(2., 2., 0., 0)?;
    let sketch = Profile::from_contours(&[&bore, &opening, &frame, &insert])?;

    assert_eq!(sketch.contours()[0].parent, Some(3));
    assert_eq!(sketch.contours()[0].depth, 3);
    assert_eq!(sketch.component_count(), 2);
    assert_eq!(sketch.area(), 68.0);
    let mesh = sketch.extrude_with(ExtrudeOptions {
        depth: 3.,
        bevel: 0.2,
        hole_bevel: Some(0.1),
        bevel_segments: 4,
        ..Default::default()
    })?;
    validate_solid(&mesh)?;
    Ok(())
}
```

`components()?` returns pairs of the original outer contour ID and a local profile containing that boundary and its immediate holes. Each child island gets a separate pair. Coordinates stay in the original sketch frame, so the parts align when assembled. The local profile numbers its own contours beginning at zero.

## Choosing an operation

| Operation | Result |
| --- | --- |
| `profile.extrude(depth)` | Sharp mesh with welded cap indices, centered along Z |
| `profile.extrude_with(options)` | UVs, normals, face labels and optional beveled caps, with strict width checks |
| `profile.extrude_fitted(options)` | A mesh and its actual options after reducing both bevel widths together if necessary |
| `profile.sweep(path)` | Closed mesh following a 3D polyline, including all holes and islands |
| `profile.sweep_sections(stations, wide)` | A sweep with positive X and Y scale factors at each station and an initial width direction |

`extrude_contours` and `sweep_contours` build a profile for one operation. Use `extrude_with_holes` or `extrude_polygon` when the caller specifies a single outer path and wants an error if a hole is nested or falls outside the outline.

In a textured extrusion or sweep, face labels 0 and 1 mark the start and end caps. Pass any side label to `profile.side_edge(label)` to retrieve its contour ID and starting vertex in `profile.contour_points(id)`. Material boundaries run counterclockwise and holes run clockwise. Each bevel strip shares the label of its side.

## Geometry checks and limits

- Paths must be finite, simple and mutually disjoint. Crossing, overlapping or touching boundaries require cleanup before import. Consecutive equal points are removed.
- Each cap bevel must be narrower than half the depth. A single segment creates a 45° chamfer and 2–16 segments approximate a quarter circle. Vertical corners use miter joins. A bevel that collapses an edge or changes nesting fails strict extrusion. Fitting searches a bounded number of widths and can return a sharp mesh. Inspect the returned options before accepting a fit.
- Sweeps transport the section along the path with minimal twist. Each station must advance and the surfaces must remain separate. Tight bends can fold an inner wall back on itself. Reduce the section or increase the bend radius if that occurs.
- `validate_solid` welds exact positions across UV and normal seams, checks that each edge has two oppositely oriented faces and each vertex has a single fan, then tests triangle intersections using a spatial hierarchy. Beveled profiles, closed sweeps and fully capped lofts run this check during construction. Cost rises when many triangles overlap in space.
- Coordinates arrive and leave as `f32`. Keep the sketch near the origin when small gaps matter. Validation covers mesh topology and surface contacts. The caller must still verify wall thickness, global orientation and manufacturing tolerances.

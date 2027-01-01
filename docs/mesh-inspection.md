# Mesh inspection

Run a geometric check before exporting a part, sending it to a slicer or using a shell as a solid. The CLI prints JSON for the visible assembly in world space. Use a part ID to check a single transformed instance. For a mirrored instance the CLI reverses triangle winding to preserve the original shell orientation.

```sh
ironshot topology assembly.glb
ironshot topology assembly.glb --part 1 --require-printable
ironshot topology assembly.glb --clip 0 --time 1.5 --weld 0.00001
```

By default a successful inspection returns exit code zero even for an open mesh. Add `--require-printable` to get a failing exit status while retaining the report on stdout. Missing selections, invalid options and exhausted budgets fail the command.

In a Rust application, pass a mesh directly to inspect it in its own coordinate system. The inspection leaves the mesh unchanged.

```rust
use ironshot::{
    geometry::{InspectionOptions, cuboid, inspect_mesh},
    glam::Vec3,
};

let plate = cuboid(Vec3::new(8., 5., 2.))?;
let report = inspect_mesh(&plate, InspectionOptions::default())?;
assert!(report.is_printable());
assert_eq!(report.signed_volume, 80.);
assert_eq!(report.shells[0].genus, Some(0));
# Ok::<(), ironshot::geometry::GeometryError>(())
```

## Read the result

| JSON field | Rust method | Meaning |
|---|---|---|
| `manifold` | `is_manifold()` | Every edge belongs to one or two faces and each vertex has a single connected fan. Excludes empty surfaces, duplicate faces and degenerate triangles. An open sheet can pass. |
| `watertight` | `is_watertight()` | Also requires zero boundary edges and no illegal surface intersections or contacts. |
| `printable` | `is_printable()` | Also requires consistent winding, nonzero signed volume for each shell and alternating orientation across nested shells. |

Each shell is a component connected through edges. A vertex shared by two otherwise independent shells fails the vertex fan check. `orientable` says whether a coherent winding is possible. `inconsistent_edges` counts adjacent face pairs that currently traverse an edge in the same direction. For valid closed shells, nesting depth zero means exterior, one means cavity and two means an island inside a cavity. A ray crossing test decides containment even in the presence of through holes. Missing nesting depth means containment was unavailable.

The CLI puts counts, shell details and diagnostic samples under `report`. Samples use zero-based triangle ordinals and representative vertex indices in the inspected mesh. For an assembly these refer to the concatenated visible geometry. Degenerate faces are omitted from adjacency and intersection tests. Duplicates remain in both and count as coplanar overlaps. Interpret `signed_volume` as material volume only after the printability check passes.

## Tolerances and cost

Exact position welding is the default, so split normals, UV seams and triangle soup can still form a closed solid. A positive `weld_tolerance` or `--weld` merges each distinct position with its nearest previously accepted representative within that distance. Earlier indices break ties. Welds do not propagate through chains of merged points. Inspect `max_weld_distance` and compare with an exact run before accepting a tolerance that could hide a real crack or collapse a thin wall.

The intersection search prunes disjoint triangle bounds with a bounding volume hierarchy. Adaptive orientation predicates distinguish actual contacts from near misses in the supplied floating-point coordinates. Shared vertices and edges are allowed unless faces also intersect beyond the shared feature. `pair_checks` counts candidate triangle pairs that reach detailed testing.

Default limits are 3,000,000 input vertices, 1,000,000 triangles, 4,096 shells and 20,000,000 pair checks per search. The Rust API can change each through `InspectionOptions`. Inspections return errors when resource limits prevent a complete result. `max_examples` caps samples per category at 16 by default without truncating the counts.

This is a geometric preflight. Manufacturing still requires process-specific checks such as minimum wall thickness, clearance, overhangs and build size. Inspect mating parts independently if their intended contact would fail an assembly-wide check.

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
| `printable` | `is_printable()` | Also requires consistent winding, nonzero signed volume for each shell and alternating orientation across nested shells. The CLI additionally checks sampled thickness when `--min-wall` is set. |

Each shell is a component connected through edges. A vertex shared by two otherwise independent shells fails the vertex fan check. `orientable` says whether a coherent winding is possible. `inconsistent_edges` counts adjacent face pairs that currently traverse an edge in the same direction. For valid closed shells, nesting depth zero means exterior, one means cavity and two means an island inside a cavity. A ray crossing test decides containment even in the presence of through holes. Missing nesting depth means containment was unavailable.

The CLI puts counts, shell details and diagnostic samples under `report`. Samples use zero-based triangle ordinals and representative vertex indices in the inspected mesh. For an assembly these refer to the concatenated visible geometry. Degenerate faces are omitted from adjacency and intersection tests. Duplicates remain in both and count as coplanar overlaps. Interpret `signed_volume` as material volume only after the printability check passes.

## Sample wall thickness

Choose a minimum in world units. For a glTF assembly measured in meters, a 1 mm requirement and 0.5 mm sampling spacing correspond to the following command.

```sh
ironshot topology assembly.glb --part 1 --min-wall 0.001 --wall-spacing 0.0005 --require-printable
```

For each sample, Ironshot follows the inward geometric face normal to the first material boundary. The length of this segment is the local thickness estimate. Rays stop at internal cavities. An air gap between solid parts does not contribute to wall thickness. Check such gaps separately with `ironshot clearance`.

The CLI includes `walls` only with `--min-wall`. If the geometry check fails, `walls` is null and `printable` is false. Otherwise `walls.minimum` describes the shortest measured segment with its two triangle indices, endpoints and thickness. `thin_samples` counts readings strictly below the threshold. `thin_triangles` counts affected source triangles. `thin_area_estimate` sums the areas of the affected sampling cells, so both sides of a plate may contribute. `examples` contains the shortest chord on each of the first affected triangles. Any short or unresolved probe fails the wall check. Inspect `unresolved_examples` for source triangles where a probe could not establish a valid exit.

```rust
use ironshot::{
    geometry::{WallOptions, cuboid, inspect_mesh_with_walls},
    glam::vec3,
};

let plate = cuboid(vec3(3., 4., 1.))?;
let mut criteria = WallOptions::new(1.25);
criteria.max_spacing = Some(1.);
let (surface, walls) = inspect_mesh_with_walls(&plate, Default::default(), criteria)?;
assert!(surface.is_printable());
let walls = walls.unwrap();
assert!(!walls.passes());
assert_eq!(walls.minimum.unwrap().thickness, 1.);
assert_eq!(walls.thin_area_estimate, 24.);
# Ok::<(), ironshot::geometry::GeometryError>(())
```

By default each triangle receives four probes. With `--wall-spacing` or `max_spacing`, divide the longest edge by the spacing and round up to obtain `n`. Each triangle receives one probe at the centroid of each of its `n²` congruent subtriangles. Large spacings can reduce the count to one. Finer spacing increases cost quadratically, especially on long narrow triangles.

**A passing sample set does not certify a global minimum.** Small features can fall between probes. Oblique walls can yield longer normal chords than the shortest surface separation. Chamfers and sharp tapers can generate short chords near an edge. Review flagged locations and repeat with finer spacing near the expected feature size. Use the actual model units and allow for rounding in imported vertex positions.

## Tolerances and cost

Exact position welding is the default, so split normals, UV seams and triangle soup can still form a closed solid. A positive `weld_tolerance` or `--weld` merges each distinct position with its nearest previously accepted representative within that distance. Earlier indices break ties. Welds do not propagate through chains of merged points. Inspect `max_weld_distance` and compare with an exact run before accepting a tolerance that could hide a real crack or collapse a thin wall.

The intersection search prunes disjoint triangle bounds with a bounding volume hierarchy. Adaptive orientation predicates distinguish actual contacts from near misses in the supplied floating-point coordinates. Shared vertices and edges are allowed unless faces also intersect beyond the shared feature. `pair_checks` counts candidate triangle pairs that reach detailed testing.

Default limits are 3,000,000 input vertices, 1,000,000 triangles, 4,096 shells and 20,000,000 pair checks per search. The Rust API can change each through `InspectionOptions`. Inspections return errors when resource limits prevent a complete result. `max_examples` caps samples per category at 16 by default without truncating the counts.

Wall probes reuse the welded geometry and the same hierarchy. The defaults allow 4,000,000 probes (`WallOptions::max_samples`) and 20,000,000 candidate ray-triangle tests (`InspectionOptions::max_pair_checks`). `walls.ray_checks` records these tests separately from triangle-pair checks. Traversal also has a hard node budget. Exceeding a budget aborts the inspection.

This is a geometric preflight. Manufacturing still requires process-specific checks such as material tolerances, overhangs and build size. Inspect mating parts independently if their intended contact would fail an assembly-wide check.

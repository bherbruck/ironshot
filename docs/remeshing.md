# Local surface remeshing

Remesh a solid or open CAD sheet toward a uniform edge length, or spend more triangles near a selected feature. Build the replacement once in model coordinates, then share it across animated instances.

## A bearing seat with finer detail

Run the [bracket example](../examples/remesh.rs) from the repository root. Omit the filename to print measurements without creating a file.

```sh
cargo run --release --no-default-features --example remesh -- bracket.obj
```

The example starts with a 120 × 50 × 10 mm plate and two polygonal bores. It requests 1.6 mm edges near the left bore and increases the length gradually to 6.4 mm away from it. The OBJ retains UVs and normals, with separate groups for the original CAD face labels. Use a fresh output path.

```rust
use ironshot::{
    geometry::{RemeshOptions, cuboid, remesh_adaptive},
    glam::vec3,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let block = cuboid(vec3(6., 3., 1.))?;
    let settings = RemeshOptions {
        iterations: 7,
        max_triangles: 10_000,
        max_deviation: Some(0.001),
        ..Default::default()
    };
    let result = remesh_adaptive(&block, settings, |p| {
        if p.x < -1. { 0.18 } else { 0.65 }
    })?;
    assert!(result.stats.splits > 0);
    assert_eq!(result.mesh.bounds(), block.bounds());
    Ok(())
}
```

The sizing function receives a local 3D position and returns a positive, finite length in the same units. It is sampled at vertices, edge centers and triangle centers. Choose a transition region wide enough to hit these samples on the initial mesh. A very small selection entirely inside a coarse triangle can fall between samples.

## Imported CAD sheets and trim loops

Choose the entry point by the topology you expect. Each operation returns a `Remeshed` value with a new mesh and edit statistics.

| Expected input | Uniform edge length | Local sizing function | Validation |
| --- | --- | --- | --- |
| Closed solids | `remesh` | `remesh_adaptive` | `validate_solid` |
| Open sheets or mixed, disjoint shells | `remesh_sheet` | `remesh_sheet_adaptive` | `validate_sheet` |

This example uses the triangle data of an 8 × 8 panel with a centered 2 × 2 cutout. The edge length grows away from the cutout. With a CAD importer, pass its existing indexed `Mesh` in place of the panel construction.

```rust
use ironshot::{
    Mesh,
    geometry::{RemeshOptions, remesh_sheet_adaptive, validate_sheet},
    glam::vec3,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut points = Vec::new();
    for r in [4., 1.] {
        points.extend([
            vec3(-r, -r, 0.), vec3(r, -r, 0.),
            vec3(r, r, 0.), vec3(-r, r, 0.),
        ]);
    }
    let mut faces = Vec::new();
    for a in 0..4 {
        let b = (a + 1) % 4;
        faces.extend([[a, b, b + 4], [a, b + 4, a + 4]]);
    }
    let panel = Mesh::new(points, faces)?.with_faces(vec![31; 8])?;
    let options = RemeshOptions {
        iterations: 6,
        max_deviation: Some(0.0001),
        ..Default::default()
    };
    let result = remesh_sheet_adaptive(&panel, options, |p| {
        let distance = (p.truncate().abs().max_element() - 1.).max(0.);
        (0.22 + distance * 0.25).min(0.85)
    })?;
    validate_sheet(&result.mesh)?;
    assert!(result.mesh.face_labels().unwrap().iter().all(|&id| id == 31));
    Ok(())
}
```

In a six-sweep run the panel went from 8 triangles to 574. Mean triangle quality rose from 0.544 to 0.941, with sampled deviation below 0.000001 model units. The quality formula is given under [reference measurements](#reference-measurements).

All original boundary vertices remain fixed. By default, long trim edges can be split at their midpoints. Both outer outlines and cutouts retain their shape and orientation. The remesher never caps a sheet or adds thickness.

For a separately tessellated neighbor that already shares the same segments, set `split_boundary_edges` to `false`. The remesher then retains the original directed trim edges. This can limit element quality near long fixed edges. An isolated triangle has no interior edge to refine in this mode. Remeshing two parts independently with boundary splitting enabled can produce different segment counts along their common trim.

`validate_sheet` accepts open edges and rejects overlapping triangles, inconsistent winding, T-junctions and disconnected vertex fans. It treats exactly matching coordinates as shared positions. A small gap between near-coincident edges may therefore form two separate boundaries. Join those edges before remeshing if they should be continuous. Input and output are checked for matching boundary-loop counts and Euler characteristics across connected components.

The [sheet tests](../src/geometry/remesh/sheet/tests.rs) verify the panel area of 60 square units, outer perimeter of 32 and inner perimeter of 8. They also check a 90° flange, a curved sheet projected onto its original facets and a tube whose texture wraps across a seam. Run them with `cargo test --release --no-default-features --lib -- geometry::remesh::sheet`.

## How a sweep works

1. Split edges above 4/3 of the local length using shared midpoint indices and conforming triangle templates.
2. Consider short edges below 4/5 of the target, shortest first. Reject contractions that change the local manifold, touch pinned vertices, fold faces or create excessively long edges.
3. Flip eligible diagonals when the worse triangle in a pair improves.
4. Move free vertices partway toward their neighbors in the tangent plane and project them onto the original triangle surface. A separate spatial index for each connected patch keeps distinct shells and CAD faces apart.

The iteration count is fixed. The defaults use five sweeps, a 45° crease threshold and a peak budget of one million triangles. The budget includes temporary refinement before contraction. Exceeding it returns an error. Local targets guide density, and some edges can remain outside the target interval.

## Features and validity

The selected validator runs on both the input and output. Supply a consistently wound mesh with no self-intersections. Exact positions are welded for editing, including coincident positions at UV or normal seams. Boundaries between explicit face labels, UV discontinuities, normal discontinuities and sharp dihedral angles are pinned. Splits can insert vertices on these edges. Existing feature vertices stay fixed.

Each output triangle retains its source CAD label when the input provides labels. Implicit triangle IDs change with tessellation. UVs and supplied vertex normals are interpolated from the source. Flat meshes stay flat-shaded. Tangents are omitted so the renderer can derive a new basis from the UVs.

`sampled_deviation` measures the largest source-to-output and output-to-source distance among the vertices, edge midpoints and centroids of each triangle. An optional `max_deviation` rejects results beyond that sampled tolerance. The measurement compares triangle meshes. It cannot certify continuous error or reconstruct analytic CAD curves. Sharp folds, very thin walls and aggressive coarsening warrant closer inspection. Reduce the local target or lower the crease threshold to preserve more detail.

## Reference measurements

The table reports release-mode runs with seven sweeps. Triangle quality is `4√3 × area / sum(squared edge lengths)`, averaged over triangles. An equilateral triangle scores 1. Counts can vary with arithmetic and target settings.

| Input | Target | Triangle count | Mean quality | Sampled deviation |
| --- | --- | --- | --- | --- |
| Two-bore bracket | 1.6–6.4 mm | 484 → 5,682 | 0.165 → 0.840 | 0.0000019 mm |
| 6 × 3 × 1 block | 0.5 | 12 → 690 | 0.498 → 0.920 | below 0.000001 |
| Unit sphere, 36 × 18 | 0.23 | 1,224 → 560 | 0.726 → 0.972 | 0.0174 |
| Torus, radii 3 and 1 | 0.47 | 1,920 → 1,192 | 0.826 → 0.959 | 0.0480 |

The [integration tests](../tests/remesh.rs) also check signed volume, shell topology, independent distances to the source sphere's facets, CAD labels, texture seams, repeatability and invalid inputs. Run them with `cargo test --release --no-default-features --test remesh`.

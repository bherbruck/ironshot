# Sculpt and mesh large distance fields

`ironshot::geometry::sdf` uses negative distances inside the solid. Keep a
positive margin between the model and all six sides of the grid. A brush
stroke sweeps a sphere along a polyline, so a fast pointer movement leaves a
continuous mark between samples.

```rust
use ironshot::{
    geometry::sdf::{Brush, BrushMode, Grid, Sculpt, Sdf, SparseMesher, SparseOptions},
    glam::{Vec3, vec3},
};

fn main() -> Result<(), ironshot::geometry::GeometryError> {
    let base = Sdf::rounded_box(Vec3::ZERO, vec3(0.74, 0.47, 0.13), 0.072)?;
    let mut model = Sculpt::new(base);
    model.stroke(
        Brush { mode: BrushMode::Carve, radius: 0.08, blend: 0.01 },
        &[vec3(-0.4, -0.2, 0.12), vec3(0.4, 0.2, 0.12)],
    )?;
    let field = model.snapshot();
    let mut grid = Grid::new(-Vec3::ONE, Vec3::ONE, [512; 3]);
    grid.max_triangles = 2_000_000;
    let options = SparseOptions { mesher: SparseMesher::SurfaceNets, ..Default::default() };
    let plan = field.plan_sparse(grid, options)?;
    println!("{} candidate bricks out of {}", plan.active_bricks(), plan.total_bricks());
    let result = plan.mesh()?;
    println!("{} triangles", result.stats.triangles);
    Ok(())
}
```

Use `BrushMode::Add` for raised material. A stroke can contain a single
point. `undo()` and `redo()` change the active history, while each
`snapshot()` remains unchanged. A new stroke replaces the redo branch.
Each sample checks the active strokes in order. A distance bound skips
the segments of a stroke when it cannot affect that sample. Each extraction
replans the complete field. For an interactive editor, preview on a
coarser grid and remesh at final resolution after the last stroke.

## Choosing the extraction method

- `field.mesh(grid)` evaluates a dense lattice, up to 4,194,304 cells.
- `field.mesh_sparse(grid, SparseOptions::default())` uses the same six
  tetrahedra per cell and the same finite differences. Brick order changes
  vertex and triangle numbering. Tests compare sorted, oriented triangles
  with bit-exact positions and normals.
- `SparseMesher::SurfaceNets` places one vertex per mixed-sign cell and
  triangulates the quads around crossed lattice edges. It emits less
  geometry for large smooth surfaces. It rounds corners and can merge
  separate sheets occupying one cell. Neither method resolves features
  missed by the lattice.

## Limits and resource use

Sparse grids allow 2 to 1,024 cells on each axis. The planner recursively
rejects regions whose center distance from the requested isovalue exceeds
the region's half-diagonal times a Lipschitz bound. For built-in primitives,
CSG and brushes use the default bound of 1. Custom fields must be deterministic
and finite, with a known upper bound on distance change per unit of travel.
Underestimating the bound can remove entire surfaces. Use `lipschitz: 0.0`
to sample all bricks when the bound is unknown.

The default active limit is 262,144 bricks. A full 1,024³ grid contains
2,097,152 bricks, so unpruned extraction at this resolution requires an
explicit increase. `Grid::new` defaults to 524,288 triangles. Both budgets
produce errors on overflow. A mesh with no surface also returns an error.

Each brick holds up to 8³ cells. A one-sample halo on all sides supplies
centered gradients, for at most 11³ distances. Native builds use Rayon
to sample batches of 64 bricks. The WebAssembly path runs sequentially.
Both emit in the same order. Distance buffers occupy at most 340,736 bytes
per batch. Additional storage includes the brick plan, temporary cell
lists, a rolling weld table, and the final mesh. The last two depend on
the shape. Raw mesh data uses 24 bytes per position and normal pair plus
12 bytes per triangle, before spare capacity and allocator overhead.

## Reproduction

```sh
cargo run --release --no-default-features --example sparse -- 1024 bead tetra
cargo run --release --no-default-features --example sparse -- 256 sphere tetra
cargo run --release --no-default-features --example sparse -- 1024 sphere nets
cargo run --release --no-default-features --example sparse -- 1024 sculpt nets
cargo run --release --no-default-features --example sparse -- 1024 sphere tetra
cargo run --release --no-default-features --example sparse -- 1024 sculpt tetra
```

One Windows x64 release run with Rust 1.100 and `RAYON_NUM_THREADS=8`
produced these results. The process working set was sampled externally
during each run and includes the Rust runtime and the output mesh. The
elapsed time covers planning and extraction, excluding compilation.
Times and sampled peaks vary by machine and load.

| Model | Grid | Method | Active bricks | Field calls | Triangles | Peak working set | Time |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| Bead | 1,024³ | Tetrahedra | 343 | 458,737 | 124,752 | 9.6 MiB | 22 ms |
| Sphere | 256³ | Tetrahedra | 2,048 | 2,737,143 | 710,712 | 27 MiB | 87 ms |
| Sphere | 1,024³ | Surface Nets | 32,048 | 42,835,155 | 3,798,588 | 93 MiB | 553 ms |
| Sculpted plate | 1,024³ | Surface Nets | 22,499 | 30,137,626 | 2,455,888 | 88 MiB | 480 ms |
| Sphere | 1,024³ | Tetrahedra | 32,048 | 42,835,155 | 11,363,664 | 300 MiB | 1.92 s |
| Sculpted plate | 1,024³ | Tetrahedra | 22,499 | 30,137,626 | 8,701,020 | 344 MiB | 2.06 s |

A dense lattice at 1,024³ would need 1,076,890,625 values, just over
4 GiB for distances alone. The sparse sphere made 3.98% as many field
calls. A thin horizontal sheet can occupy much of a single slab, so weld
table size depends on orientation. For the sculpted plate in tetrahedron
mode the table peaked at 1,249,966 live entries, compared with 76,470 for
the sphere at the same resolution.

//! cargo run --release --no-default-features --example sparse -- 1024 sculpt nets
use ironshot::{
    geometry::sdf::{Brush, BrushMode, Grid, Sculpt, Sdf, SparseMesher, SparseOptions},
    glam::{Vec3, vec3},
};
use std::{error::Error, time::Instant};

fn model(name: &str) -> Result<Sdf, Box<dyn Error>> {
    match name {
        "sphere" => Ok(Sdf::sphere(Vec3::ZERO, 0.62)?),
        "bead" => Ok(Sdf::sphere(vec3(0.37, -0.21, 0.13), 0.065)?),
        "sculpt" => {
            // Sweep two ribs onto a plate and cut one uninterrupted channel
            // through both ribs. All lengths are in the same model units.
            let mut sculpt =
                Sculpt::new(Sdf::rounded_box(Vec3::ZERO, vec3(0.74, 0.47, 0.13), 0.072)?);
            let rib = Brush {
                mode: BrushMode::Add,
                radius: 0.088,
                blend: 0.048,
            };
            for y in [-0.23, 0.23] {
                sculpt.stroke(
                    rib,
                    &[
                        vec3(-0.55, y, 0.12),
                        vec3(-0.1, 0.5 * y, 0.12),
                        vec3(0.55, y, 0.12),
                    ],
                )?;
            }
            let cut = Brush {
                mode: BrushMode::Carve,
                radius: 0.097,
                blend: 0.014,
            };
            sculpt.stroke(cut, &[vec3(-0.17, -0.55, 0.14), vec3(0.12, 0.55, 0.14)])?;
            Ok(sculpt.snapshot())
        }
        _ => Err("choose sphere, bead or sculpt".into()),
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let n: u32 = args.next().as_deref().unwrap_or("256").parse()?;
    let name = args.next().unwrap_or_else(|| "sculpt".into());
    let mesher = match args.next().as_deref().unwrap_or("nets") {
        "nets" => SparseMesher::SurfaceNets,
        "tetra" => SparseMesher::Tetrahedra,
        _ => return Err("choose nets or tetra".into()),
    };
    let mut grid = Grid::new(-Vec3::ONE, Vec3::ONE, [n; 3]);
    grid.max_triangles = 16_777_216;
    let field = model(&name)?;
    let start = Instant::now();
    let plan = field.plan_sparse(
        grid,
        SparseOptions {
            mesher,
            ..Default::default()
        },
    )?;
    let planning = start.elapsed();
    let output = plan.mesh()?;
    let elapsed = start.elapsed();
    let stats = output.stats;
    let dense_values = (u64::from(n) + 1).pow(3);
    let calls = stats.brick_samples + stats.planning_samples;
    println!("{name} {n}³ {mesher:?}, {planning:.3?} planning, {elapsed:.3?} total");
    println!(
        "{} of {} bricks active, {} cells visited, {} surface cells",
        stats.active_bricks, stats.total_bricks, stats.visited_cells, stats.surface_cells
    );
    println!(
        "{calls} field calls versus {dense_values} dense lattice values ({:.2}%)",
        100. * calls as f64 / dense_values as f64
    );
    println!(
        "{} peak distance bytes, {} peak weld entries",
        stats.peak_sample_values * 4,
        stats.peak_cache_entries
    );
    println!(
        "{} vertices, {} triangles, {} mesh payload bytes",
        stats.vertices,
        stats.triangles,
        stats.vertices * 24 + stats.triangles * 12
    );
    println!("bounds {:?}", output.mesh.bounds());
    Ok(())
}

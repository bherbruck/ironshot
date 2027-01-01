//! Refine a two-bore bracket near its left bearing seat. Optionally export
//! the result as a UV-mapped OBJ with one group per CAD face.
//! cargo run --release --no-default-features --example remesh -- bracket.obj

use ironshot::{
    Mesh,
    geometry::{
        ExtrudeOptions, RemeshOptions, extrude_polygon, remesh_adaptive, rounded_rectangle,
    },
    glam::{Vec2, vec2},
};
use std::{
    error::Error,
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

fn mean_quality(mesh: &Mesh) -> f64 {
    let mut sum = 0.;
    for tri in mesh.indices() {
        let [a, b, c] = tri.map(|i| mesh.positions()[i as usize].as_dvec3());
        let squares = a.distance_squared(b) + b.distance_squared(c) + c.distance_squared(a);
        sum += 12f64.sqrt() * (b - a).cross(c - a).length() / squares;
    }
    sum / mesh.indices().len() as f64
}

fn export(path: &Path, mesh: &Mesh) -> io::Result<()> {
    let mut out = BufWriter::new(File::create_new(path)?);
    for p in mesh.positions() {
        writeln!(out, "v {} {} {}", p.x, p.y, p.z)?;
    }
    for uv in mesh.uvs().unwrap() {
        writeln!(out, "vt {} {}", uv.x, 1. - uv.y)?;
    }
    for n in mesh.normals().unwrap() {
        writeln!(out, "vn {} {} {}", n.x, n.y, n.z)?;
    }
    let mut previous = None;
    for (tri, &label) in mesh.indices().iter().zip(mesh.face_labels().unwrap()) {
        if previous != Some(label) {
            writeln!(out, "g face_{label}")?;
            previous = Some(label);
        }
        let [a, b, c] = tri.map(|i| i + 1);
        writeln!(out, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}")?;
    }
    out.flush()
}

fn main() -> Result<(), Box<dyn Error>> {
    // Dimensions and targets are millimeters. Both bores are polygonal.
    let seat = vec2(-30., 0.);
    let outline = rounded_rectangle(120., 50., 4., 5)?;
    let circle = rounded_rectangle(20., 20., 10., 12)?;
    let bore = |center: Vec2| circle.iter().map(|p| *p + center).collect::<Vec<_>>();
    let plate = extrude_polygon(
        &outline,
        &[&bore(seat), &bore(-seat)],
        ExtrudeOptions {
            depth: 10.,
            uv_scale: 0.01,
            ..Default::default()
        },
    )?;
    let options = RemeshOptions {
        iterations: 7,
        max_triangles: 50_000,
        max_deviation: Some(0.001),
        ..Default::default()
    };
    let result = remesh_adaptive(&plate, options, |p| {
        let clearance = (p.truncate().distance(seat) - 10.).max(0.);
        (1.6 + 0.14 * clearance).min(6.4)
    })?;
    println!(
        "Triangles {} → {}, mean triangle quality {:.3} → {:.3}",
        plate.indices().len(),
        result.mesh.indices().len(),
        mean_quality(&plate),
        mean_quality(&result.mesh)
    );
    println!(
        "{} splits, {} collapses, {} flips, sampled deviation {:.7} mm",
        result.stats.splits,
        result.stats.collapses,
        result.stats.flips,
        result.stats.sampled_deviation
    );
    if let Some(path) = std::env::args_os().nth(1) {
        export(Path::new(&path), &result.mesh)?;
    }
    Ok(())
}

//! A slotted mounting plate with four bolt holes and two different rim radii.
//! Run with cargo run --no-default-features --example profiles -- plate.ppm
use ironshot::{
    Camera, Frame, Instance, Material, Rasterizer, Scene, Studio,
    geometry::{ExtrudeOptions, extrude_polygon, rounded_rectangle},
    glam::{Vec2, vec2, vec3},
};
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
};

fn main() -> Result<(), Box<dyn Error>> {
    let outer = rounded_rectangle(4., 2.5, 0.45, 12)?;
    let slot = rounded_rectangle(2.45, 0.95, 0.475, 16)?;
    let bore = rounded_rectangle(0.4, 0.4, 0.2, 10)?;
    let bolts = [
        vec2(-1.55, -0.8),
        vec2(1.55, -0.8),
        vec2(1.55, 0.8),
        vec2(-1.55, 0.8),
    ]
    .map(|center| bore.iter().map(|&p| center + p).collect::<Vec<Vec2>>());
    let mut holes = vec![slot.as_slice()];
    holes.extend(bolts.iter().map(Vec::as_slice));
    let plate = extrude_polygon(
        &outer,
        &holes,
        ExtrudeOptions {
            depth: 0.4,
            bevel: 0.09,
            hole_bevel: Some(0.045),
            bevel_segments: 5,
            ..Default::default()
        },
    )?;
    println!(
        "{} openings, {} triangles",
        holes.len(),
        plate.indices().len()
    );

    let mut scene = Scene::default();
    scene.lighting.studio = Some(Studio::default());
    let finish = Material {
        metallic: 0.58,
        roughness: 0.27,
        ..Material::srgb([53, 162, 168])
    };
    scene.push(Instance::new(plate, finish));
    let camera = Camera {
        eye: vec3(2.5, 3.5, 6.5),
        ..Default::default()
    };
    let mut frame = Frame::new(800, 560)?;
    Rasterizer::default().render(&scene, &camera, &mut frame);
    assert!(
        frame.pick(400, 280).is_none(),
        "the center slot must be open"
    );
    assert!(frame.ids().iter().any(|&id| id != 0));
    if let Some(path) = std::env::args_os().nth(1) {
        let mut writer = BufWriter::new(File::create_new(path)?);
        write!(writer, "P6\n{} {}\n255\n", frame.width(), frame.height())?;
        for pixel in frame.rgba().as_chunks::<4>().0 {
            writer.write_all(&pixel[..3])?;
        }
        writer.flush()?;
    }
    Ok(())
}

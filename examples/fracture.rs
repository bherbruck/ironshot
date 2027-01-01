//! Run with `cargo run --no-default-features --example fracture -- plate.ppm`.
//! The optional output is a three-frame contact sheet in binary PPM format.

use ironshot::{
    Camera, Frame, Instance, Material, Rasterizer, Scene, Studio,
    fracture::{Options, Seeds, generate},
    geometry,
    glam::{Vec3, vec3},
    rigid::{Floor, World},
};
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    time::Duration,
};

fn main() -> Result<(), Box<dyn Error>> {
    let block = geometry::cuboid(vec3(2.4, 1.75, 0.7))?;
    let impact = vec3(-0.36, 0.12, 0.35);
    let split = generate(
        &block,
        Seeds {
            count: 24,
            seed: 19,
            impact: Some(impact),
        },
        Options {
            density: 700.,
            ..Default::default()
        },
    )?;
    println!(
        "{} shards, {} shared faces, volume {:.3} m³",
        split.shards.len(),
        split.adjacency.len(),
        split.total_volume()
    );

    let mut scene = Scene::default();
    scene.lighting.studio = Some(Studio::default());
    let glaze = Material {
        roughness: 0.24,
        metallic: 0.24,
        ..Material::srgb([45, 153, 159])
    };
    let core = Material {
        roughness: 0.72,
        ..Material::srgb([246, 164, 85])
    };
    let mut world = World::default();
    world.floor = Some(Floor {
        height: -1.28,
        restitution: 0.32,
        ..Floor::default()
    });
    world.gravity = Vec3::NEG_Y * 5.0;
    let release = Duration::from_millis(150);
    for shard in &split.shards {
        // Use the actual clipped hull for collisions. Both materials share the
        // same rigid transform and the pivot is the fragment's mass center.
        let mut body = shard.body(&mut world)?;
        body.release = release;
        let index = world.add_body(body)?;
        for visual in shard.instances(glaze, core)? {
            scene.push(visual);
            world.bind(index, scene.instances.last().unwrap())?;
        }
        let radial = shard.pivot - impact;
        let velocity = radial * 1.8 + Vec3::Z * 0.6;
        let lever = Vec3::Y.cross(radial).normalize_or_zero() * 0.06 * shard.inner_radius;
        world.impulse(index, release, lever, velocity * shard.mass)?;
    }

    // Before release, draw the single source mesh so coincident internal
    // caps cannot show through subpixel seams in the original surface.
    let intact = scene.push(Instance::new(block, glaze));
    let mut solver = world.solver()?;
    let mut renderer = Rasterizer::default();
    let camera = Camera {
        eye: vec3(2.2, 1.7, 5.8),
        ..Default::default()
    };
    let mut frame = Frame::new(480, 400)?;
    let mut panels = Vec::new();
    for ms in [0, 350, 610] {
        let time = Duration::from_millis(ms);
        solver.seek(time)?;
        solver.apply(&mut scene)?;
        for item in &mut scene.instances {
            item.visible = (item.id == intact) == (time <= release);
        }
        scene.validate()?;
        renderer.render(&scene, &camera, &mut frame);
        let occupied = frame.ids().iter().filter(|&&id| id != 0).count();
        println!("{ms:3} ms  {occupied} covered pixels");
        panels.push(frame.rgba().to_vec());
    }
    if let Some(path) = std::env::args_os().nth(1) {
        let mut file = BufWriter::new(File::create_new(path)?);
        let width = frame.width() as usize;
        let height = frame.height() as usize;
        write!(file, "P6\n{} {height}\n255\n", width * panels.len())?;
        for row in 0..height {
            for panel in &panels {
                let bytes = &panel[row * width * 4..(row + 1) * width * 4];
                for rgba in bytes.as_chunks::<4>().0 {
                    file.write_all(&rgba[..3])?;
                }
            }
        }
        file.flush()?;
    }
    Ok(())
}

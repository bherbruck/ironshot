//! Compare indirect lighting with the same final sample count.
//! Left uses BSDF sampling. Right adds an independent training pass.
//!
//! cargo run --release --no-default-features --example guiding -- bounce.ppm 32

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, PathTracer, Projection, Scene, geometry,
    glam::{Mat4, Vec3, vec3},
    trace::Guiding,
};
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    time::Instant,
};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "bounce.ppm".into());
    let samples = args.next().as_deref().unwrap_or("32").parse()?;
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::splat(0.01);
    scene.lighting.lights = vec![DirectionalLight::new(-Vec3::Z, Vec3::splat(110.0))];
    let matte = Material {
        albedo: Vec3::splat(0.85),
        roughness: 1.0,
        base_ior: 1.0,
        ..Default::default()
    };
    scene.push(Instance::new(
        geometry::cuboid(vec3(2.1, 1.36, 0.06))?,
        matte,
    ));
    for (x, y, radius, height) in [
        (-0.43, 0.0, 0.41, 0.32),
        (0.39, 0.18, 0.25, 0.42),
        (0.28, -0.31, 0.14, 0.18),
    ] {
        let shape = geometry::cylinder(radius, height, 72)?;
        let pose = Mat4::from_translation(vec3(x, y, height * 0.5 + 0.03))
            * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2);
        scene.push(Instance::new(shape, matte).with_transform(pose));
    }

    // The directional source points away from the visible surfaces.
    // Only these two off-camera matte reflectors can light the image.
    for (x, albedo) in [
        (-1.85, vec3(0.98, 0.36, 0.09)),
        (1.85, vec3(0.08, 0.4, 1.0)),
    ] {
        let panel = geometry::cuboid(vec3(1.1, 1.3, 0.01))?;
        scene.push(
            Instance::new(panel, Material { albedo, ..matte })
                .with_transform(Mat4::from_translation(vec3(x, 0.0, 2.3))),
        );
    }
    let camera = Camera {
        eye: 2.0 * Vec3::Z,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 1.55 },
        ..Default::default()
    };
    scene.validate()?;
    let tracer = PathTracer {
        samples,
        bounces: 1,
        seed: 53,
    };
    let mut left = Frame::new(224, 152)?;
    let mut right = left.clone();
    left.enable_linear();
    right.enable_linear();
    let start = Instant::now();
    let prepared = tracer.prepare(&scene);
    let built = start.elapsed();
    prepared.render(&camera, &mut left);
    let ordinary = start.elapsed() - built;
    let options = Guiding {
        paths: 131_072,
        cell_size: 0.25,
        strength: 0.8,
    };
    let train = Instant::now();
    let guided = prepared.with_guiding(&camera, right.aspect(), options);
    let training = train.elapsed();
    guided.render(&camera, &mut right);
    let total = train.elapsed();
    println!(
        "Shared build {built:.2?}, ordinary {ordinary:.2?}, guided {total:.2?} including {training:.2?} training"
    );
    let mean = |frame: &Frame| {
        let pixels = frame.linear().unwrap();
        pixels.iter().sum::<Vec3>() / pixels.len() as f32
    };
    println!(
        "Training paths {}   Active cells {}",
        options.paths,
        guided.guiding_cells()
    );
    println!(
        "Mean linear RGB   left {:.4}   right {:.4}",
        mean(&left),
        mean(&right)
    );
    let mut file = BufWriter::new(File::create(&path)?);
    writeln!(file, "P6\n{} {}\n255", 2 * left.width(), left.height())?;
    for y in 0..left.height() as usize {
        for frame in [&left, &right] {
            let row = frame.width() as usize * 4;
            for rgba in frame.rgba()[y * row..(y + 1) * row].as_chunks::<4>().0 {
                file.write_all(&rgba[..3])?;
            }
        }
    }
    file.flush()?;
    println!("Wrote {path}");
    Ok(())
}

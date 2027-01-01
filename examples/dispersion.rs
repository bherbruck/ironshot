//! A white slit viewed through three identical 30° glass prisms.
//! From top to bottom, dispersion is off, Vd = 60 and Vd = 20.
//!
//! `cargo run --release --no-default-features --example dispersion -- prism.ppm 128`

use ironshot::{
    Camera, Frame, Instance, Material, Mesh, PathTracer, Projection, Renderer, Scene, geometry,
    glam::{Mat4, Vec3, vec3},
};
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    sync::Arc,
};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "prism.ppm".into());
    let samples = args.next().as_deref().unwrap_or("128").parse()?;
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = vec3(0.028, 0.044, 0.085);
    scene.lighting.background = Vec3::ZERO;

    // Tilt the rear face of a closed block. The incoming camera ray is
    // perpendicular to the front face, so only the exit changes direction.
    let angle = 30_f32.to_radians();
    let shape = geometry::cuboid(vec3(2.0, 0.31, 1.6))?;
    let mut points = shape.positions().to_vec();
    for point in &mut points {
        if point.z < 0.0 {
            point.z += angle.tan() * point.x;
        }
    }
    let prism = Arc::new(Mesh::new(points, shape.indices().to_vec())?);
    let base_ior = 1.6;
    for (y, abbe) in [(0.35, 0.0), (0.0, 60.0), (-0.35, 20.0)] {
        let glass = Material {
            abbe,
            base_ior,
            roughness: 0.0,
            ..Material::glass()
        };
        scene.push(
            Instance::new(Arc::clone(&prism), glass)
                .with_transform(Mat4::from_translation(Vec3::Y * y)),
        );
    }

    // Position the slit using Snell's law at the reference wavelength.
    // Every visible hue comes from refraction of the same white emitter.
    let deviation = (base_ior * angle.sin()).asin() - angle;
    let slit = geometry::cuboid(vec3(0.025, 1.2, 0.001))?;
    let lamp = Material {
        emission: Vec3::splat(3.0),
        ..Default::default()
    };
    scene.push(
        Instance::new(slit, lamp).with_transform(Mat4::from_translation(vec3(
            -10.0 * deviation.tan(),
            0.0,
            -10.8,
        ))),
    );
    let camera = Camera {
        eye: 3.0 * Vec3::Z,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 1.14 },
        ..Default::default()
    };
    let mut frame = Frame::new(400, 216)?;
    PathTracer {
        samples,
        bounces: 2,
        seed: 4,
    }
    .render_frame(&scene, &camera, &mut frame)?;
    let mut file = BufWriter::new(File::create(&path)?);
    writeln!(file, "P6\n{} {}\n255", frame.width(), frame.height())?;
    for pixel in frame.rgba().as_chunks::<4>().0 {
        file.write_all(&pixel[..3])?;
    }
    file.flush()?;
    println!("Wrote {path}");
    Ok(())
}

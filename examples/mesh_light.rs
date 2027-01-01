//! Light a studio entirely with two triangular meshes.
//! Run with `cargo run --no-default-features --example mesh_light -- studio.ppm 32`.

use ironshot::{
    Camera, Frame, Instance, Material, Mesh, PathTracer, Renderer, Scene,
    denoise::Denoiser,
    geometry,
    glam::{Mat4, Vec3, vec3},
};
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "studio.ppm".into());
    let samples = args.next().as_deref().unwrap_or("32").parse()?;
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::ZERO;

    let ground = geometry::cuboid(vec3(24.0, 0.1, 24.0))?;
    scene.push(
        Instance::new(ground, Material::srgb([127, 131, 140]))
            .with_transform(Mat4::from_translation(-Vec3::Y * 0.05)),
    );
    let sphere = geometry::sphere(0.8, 64, 32)?;
    scene.push(
        Instance::new(sphere, Material::steel())
            .with_transform(Mat4::from_translation(Vec3::Y * 0.8)),
    );

    // The path tracer samples each emitting triangle automatically.
    // These panels are visible in the camera and in the steel reflection.
    for (side, emission) in [(-1.0, vec3(10.0, 2.2, 0.35)), (1.0, vec3(0.5, 3.5, 10.0))] {
        let points = vec![
            vec3(1.35 * side, 0.02, -0.7),
            vec3(1.90 * side, 0.02, 0.65),
            vec3(1.65 * side, 1.95, 0.0),
        ];
        let lamp = Mesh::new(points, vec![[0, 1, 2]])?;
        scene.push(Instance::new(
            lamp,
            Material {
                emission,
                ..Default::default()
            },
        ));
    }

    let camera = Camera {
        eye: vec3(0.0, 1.85, 4.0),
        target: vec3(0.0, 0.80, 0.0),
        ..Default::default()
    };
    let backend = args.next().unwrap_or_else(|| "cpu".to_owned());
    let scale: u32 = args.next().as_deref().unwrap_or("1").parse()?;
    if !(1..=16).contains(&scale) {
        return Err("scale must be in 1..=16".into());
    }
    let mut frame = Frame::new(320 * scale, 180 * scale)?;
    frame.enable_linear();
    let mut renderer: Box<dyn Renderer> = match backend.as_str() {
        "cpu" => Box::new(PathTracer {
            samples,
            bounces: 2,
            seed: 42,
        }),
        #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
        "gpu" => Box::new(ironshot::gpu::trace::GpuPathTracer::headless(samples, 2)?),
        #[cfg(all(feature = "cycles", not(target_arch = "wasm32")))]
        "cycles" => Box::new(ironshot::cycles::Cycles::new(ironshot::cycles::Settings {
            samples,
            bounces: 2,
            gpu: true,
            denoise: true,
            ..Default::default()
        })),
        _ => return Err("use cpu, gpu or cycles with the corresponding Cargo feature".into()),
    };
    renderer.render_frame(&scene, &camera, &mut frame)?;
    if backend != "cycles" {
        Denoiser::default().spatial(&mut frame, &scene, &camera)?;
    }
    let mut file = BufWriter::new(File::create(&path)?);
    writeln!(file, "P6\n{} {}\n255", frame.width(), frame.height())?;
    for pixel in frame.rgba().as_chunks::<4>().0 {
        file.write_all(&pixel[..3])?;
    }
    file.flush()?;
    println!("Wrote {path}");
    Ok(())
}

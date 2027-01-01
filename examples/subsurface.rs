//! Backlit resin samples with the same shape and surface finish.
//! Left to right: local shading, a long mean free path, a short mean free path.
//!
//! cargo run --no-default-features --example subsurface -- resin.ppm 64

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, PathTracer, Projection, Renderer, Scene,
    geometry,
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
    let path = args.next().unwrap_or_else(|| "resin.ppm".into());
    let samples = args.next().as_deref().unwrap_or("32").parse::<u32>()?;
    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.035, 0.049, 0.073);
    scene.lighting.ambient = Vec3::splat(0.035);
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(-0.24, 0.46, -1.0), Vec3::splat(6.5)),
        DirectionalLight::new(vec3(0.65, 1.0, 0.55), vec3(0.55, 0.61, 0.70)),
    ];
    let sphere = Arc::new(geometry::sphere(0.75, 48, 24)?);
    let stand = Arc::new(geometry::cylinder(0.49, 0.14, 48)?);
    for (x, scattering) in [(-1.9, 0.0), (0.0, 1.2), (1.9, 6.0)] {
        // Keep transmission zero. The collision rate and Beer coefficients
        // are per unit of geometry. Scaling the geometry by k requires
        // dividing both by k to preserve its optical thickness.
        let resin = Material {
            albedo: vec3(0.94, 0.76, 0.48),
            subsurface: 0.95,
            scattering,
            absorption: vec3(0.10, 0.74, 1.85),
            phase_g: 0.3,
            roughness: 0.36,
            ..Default::default()
        };
        scene.push(
            Instance::new(Arc::clone(&sphere), resin)
                .with_transform(Mat4::from_translation(vec3(x, 0.0, 0.0))),
        );
        scene.push(
            Instance::new(Arc::clone(&stand), Material::brushed_aluminum())
                .with_transform(Mat4::from_translation(vec3(x, -0.76, 0.0))),
        );
    }
    let camera = Camera {
        eye: vec3(0.0, 0.75, 6.0),
        target: vec3(0.0, -0.05, 0.0),
        projection: Projection::Orthographic { height: 2.35 },
        ..Default::default()
    };
    let mut frame = Frame::new(300, 120)?;
    frame.enable_linear();
    // The random walk at the primary surface includes all its internal
    // collisions even with scene-level indirect lighting switched off.
    PathTracer {
        samples,
        bounces: 0,
        seed: 17,
    }
    .render_frame(&scene, &camera, &mut frame)?;
    // At preview budgets, smooth the Monte Carlo noise before output.
    // Part IDs and depth keep the filter from blurring the silhouettes.
    ironshot::denoise::Denoiser::default().spatial(&mut frame, &scene, &camera)?;
    let mut output = BufWriter::new(File::create(&path)?);
    writeln!(output, "P6\n{} {}\n255", frame.width(), frame.height())?;
    for rgba in frame.rgba().as_chunks::<4>().0 {
        output.write_all(&rgba[..3])?;
    }
    output.flush()?;
    println!("Wrote {path}");
    Ok(())
}

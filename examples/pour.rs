//! Time and render a pressurised jet striking a metal sphere.
//! cargo run --release --example pour -- pour.png 0.48
//! Use --no-default-features to benchmark without encoding an image.

use ironshot::{
    Camera, Exposure, Frame, Instance, Material, Mesh, Projection, Rasterizer, Scene, Studio,
    fluid::{Emitter, Flip, Liquid},
    geometry::{cylinder, lathe_profile, sdf::Sdf, sphere},
    glam::{Mat4, Vec3, vec2, vec3},
};
use std::{
    error::Error,
    sync::Arc,
    time::{Duration, Instant},
};

fn mesh_volume(mesh: &Mesh) -> f64 {
    mesh.indices()
        .iter()
        .map(|&face| {
            let [a, b, c] = face.map(|i| mesh.positions()[i as usize].as_dvec3());
            a.dot(b.cross(c)) / 6.
        })
        .sum::<f64>()
        .abs()
}

fn main() -> Result<(), Box<dyn Error>> {
    let requested = Duration::try_from_secs_f64(
        std::env::args()
            .nth(2)
            .as_deref()
            .unwrap_or("0.48")
            .parse()?,
    )?;
    let center = vec3(0., 0.069, 0.);
    let radius = 0.058;
    let nozzle = Emitter {
        center: vec3(-0.024, 0.254, 0.008),
        velocity: -1.35 * Vec3::Y,
        radius: 0.019,
        rate: 2920,
        ..Default::default()
    };
    let liquid = Liquid {
        min: vec3(-0.13, 0., -0.13),
        max: vec3(0.13, 0.33, 0.13),
        spacing: 0.008,
        emitters: vec![nozzle],
        obstacles: vec![Sdf::sphere(center, radius)?],
        ..Default::default()
    };
    let start = Instant::now();
    let mut shot = liquid.flip_solver(Flip {
        spray_rate: 28.,
        spray_threshold: 0.19,
        max_spray: 450,
        ..Default::default()
    })?;
    let setup = start.elapsed();
    let start = Instant::now();
    shot.seek(requested)?;
    let elapsed = start.elapsed();
    println!(
        "setup {setup:.2?}, physics {elapsed:.2?}, {} markers, {} spray tracers",
        shot.particles().len(),
        shot.spray().len()
    );
    if let Some(stats) = shot.projection() {
        println!(
            "{} wet cells, {} PCG iterations, RMS divergence {:.6} -> {:.6} /s",
            stats.wet_cells, stats.iterations, stats.divergence_before, stats.divergence_after
        );
    }
    let start = Instant::now();
    let mesh = shot.volume_mesh(liquid.spacing * 0.45)?;
    let elapsed = start.elapsed();
    if let Some(mesh) = &mesh {
        println!(
            "mesh {elapsed:.2?}, {} triangles, {:.2} mL marker volume, {:.2} mL mesh volume",
            mesh.indices().len(),
            shot.marker_volume() * 1e6,
            mesh_volume(mesh) * 1e6
        );
    }

    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.009, 0.015, 0.023);
    scene.lighting.studio = Some(Studio {
        intensity: 0.85,
        rotation: 0.57,
    });
    let water = Material {
        albedo: vec3(0.022, 0.28, 0.39),
        base_ior: 1.333,
        roughness: 0.135,
        metallic: 0.42,
        clearcoat: 0.95,
        coat_roughness: 0.08,
        ..Default::default()
    };
    if let Some(mesh) = mesh {
        scene.push(Instance::new(mesh, water));
    }
    let bead = Arc::new(sphere(1., 10, 6)?);
    for d in shot.spray() {
        let transform =
            Mat4::from_translation(d.position) * Mat4::from_scale(Vec3::splat(d.radius));
        scene.push(Instance::new(bead.clone(), water).with_transform(transform));
    }
    let brass = Material {
        albedo: vec3(0.86, 0.43, 0.15),
        metallic: 0.88,
        roughness: 0.24,
        ..Default::default()
    };
    let graphite = Material {
        albedo: vec3(0.052, 0.068, 0.083),
        metallic: 0.74,
        roughness: 0.29,
        ..Default::default()
    };
    scene.push(
        Instance::new(sphere(radius, 96, 64)?, brass)
            .with_transform(Mat4::from_translation(center)),
    );
    scene.push(
        Instance::new(cylinder(0.026, 0.022, 64)?, graphite)
            .with_transform(Mat4::from_translation(Vec3::Y * 0.011)),
    );
    let nozzle_profile = [
        vec2(0.019, 0.321),
        vec2(0.019, 0.252),
        vec2(0.021, 0.249),
        vec2(0.025, 0.249),
        vec2(0.027, 0.251),
        vec2(0.027, 0.263),
        vec2(0.026, 0.264),
        vec2(0.026, 0.266),
        vec2(0.027, 0.267),
        vec2(0.027, 0.281),
        vec2(0.022, 0.288),
        vec2(0.022, 0.321),
    ];
    let offset = Mat4::from_translation(nozzle.center.with_y(0.));
    scene.push(
        Instance::new(lathe_profile(&nozzle_profile, 96, 32.)?, brass).with_transform(offset),
    );
    scene.push(
        Instance::new(cylinder(0.0265, 0.002, 64)?, graphite)
            .with_transform(offset * Mat4::from_translation(Vec3::Y * 0.265)),
    );
    let tray = ironshot::geometry::cuboid(vec3(0.26, 0.015, 0.26))?;
    scene.push(
        Instance::new(tray, graphite).with_transform(Mat4::from_translation(Vec3::NEG_Y * 0.0075)),
    );
    scene.validate()?;
    let camera = Camera {
        eye: vec3(0.17, 0.243, 0.505),
        target: vec3(0., 0.135, 0.),
        projection: Projection::Perspective { fov_y: 0.625 },
        ..Default::default()
    };
    let mut frame = Frame::new(720, 840)?;
    let mut exposure = Exposure::new(&frame, 2)?;
    let start = Instant::now();
    exposure.render(
        &mut frame,
        &scene.lighting,
        [((), 1.)].into_iter(),
        |(), f| Rasterizer::default().render(&scene, &camera, f),
    );
    println!("CPU raster {:.2?}", start.elapsed());
    #[cfg(feature = "import")]
    {
        let path = std::env::args_os()
            .nth(1)
            .unwrap_or_else(|| "pour.png".into());
        image::save_buffer(
            path,
            frame.rgba(),
            frame.width(),
            frame.height(),
            image::ColorType::Rgba8,
        )?;
    }
    Ok(())
}

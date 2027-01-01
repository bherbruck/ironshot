//! Furnace plume, simulated once and traced in two overlapping grids.
//! cargo run --release --example volume -- plume.png 48 480 1520
//! cargo run --release --features gpu --example volume -- plume.png 48 480 1520 ray-query

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, PathTracer, Projection, Scene,
    denoise::Denoiser,
    geometry,
    glam::{Mat4, Vec3, vec2, vec3},
    post::PostProcess,
    smoke::{Plume, Source},
    trace::{Phase, VolumeGrid, VolumeMedium, Voxel},
};
use std::{error::Error, time::Duration};

// Add fine eddies only while sampling the snapshot. Each displacement
// component is independent of its own axis, with zero divergence.
fn eddy(p: Vec3) -> Vec3 {
    vec3(
        (p.y + p.z.cos()).sin(),
        (p.z - p.x.sin()).cos(),
        (p.x + p.y.cos()).sin(),
    )
}

fn plume(time: Duration) -> Result<VolumeGrid, Box<dyn Error>> {
    let domain = Plume {
        sources: vec![Source {
            turbulence: 1.6,
            velocity: Vec3::Y * 2.35,
            ..Default::default()
        }],
        min: vec3(-0.57, 0., -0.7),
        cell_size: 0.025,
        cells: [60, 104, 56],
        vorticity: 12.0,
        wind: vec3(0.18, 0., 0.13),
        cooling: 2.98,
        ..Default::default()
    };
    let mut solver = domain.solver()?;
    solver.seek(time)?;
    let max = domain.min + Vec3::from_array(domain.cells.map(|n| n as f32)) * domain.cell_size;
    // Sample the solver's trilinear interpolant on a finer lattice. Heat
    // controls the colour and intensity of this illustrative transfer curve.
    Ok(VolumeGrid::from_fn(
        domain.min,
        max,
        domain.cells.map(|n| n * 2),
        VolumeMedium {
            scattering: 1.85,
            absorption: vec3(0.75, 0.6, 0.49),
            phase: Phase::HenyeyGreenstein(0.24),
        },
        |p| {
            let advected = p - vec3(0.18, 0.83, 0.13) * time.as_secs_f32();
            let detail = eddy(31. * advected + eddy(54. * advected) * 0.55);
            let swirl = eddy(15. * advected + detail * 0.8);
            let offset = (swirl * 0.045 + detail * 0.018) * (p.y * 3.).min(1.);
            let gas = solver.sample(p + offset);
            let h = gas.heat;
            Voxel {
                density: gas.density,
                emission: gas.density * h * h * h * vec3(108., 19.5 * h, 0.5 * h.powi(3)),
            }
        },
    )?)
}

fn burner() -> Result<Scene, Box<dyn Error>> {
    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.004, 0.009, 0.022);
    scene.lighting.ambient = vec3(0.10, 0.16, 0.26);
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(-1., 0.35, -0.63), vec3(1.28, 4.7, 8.5)),
        DirectionalLight::new(vec3(0.77, 0.47, 0.68), vec3(1.8, 0.72, 0.26)),
    ];
    let blue = Material::anodized(vec3(0.09, 0.12, 0.16));
    let rim = [
        vec2(0.145, -0.25),
        vec2(0.34, -0.25),
        vec2(0.34, -0.22),
        vec2(0.235, -0.16),
        vec2(0.202, -0.045),
        vec2(0.202, 0.07),
        vec2(0.19, 0.082),
        vec2(0.154, 0.082),
        vec2(0.145, 0.07),
        vec2(0.145, -0.25),
    ];
    scene.push(Instance::new(
        geometry::lathe_profile(&rim, 128, 30.)?,
        blue,
    ));
    for (radius, y) in [
        (0.202, 0.043),
        (0.202, 0.01),
        (0.202, -0.023),
        (0.34, -0.236),
    ] {
        scene.push(
            Instance::new(geometry::torus(radius, 0.011, 128, 12)?, Material::copper())
                .with_transform(Mat4::from_translation(Vec3::Y * y)),
        );
    }
    scene.push(
        Instance::new(
            geometry::cylinder(2.2, 0.1, 128)?,
            Material {
                albedo: vec3(0.015, 0.019, 0.028),
                roughness: 0.56,
                ..blue
            },
        )
        .with_transform(Mat4::from_translation(Vec3::Y * -0.3)),
    );
    scene.validate()?;
    Ok(scene)
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next();
    let samples = args.next().map(|v| v.parse()).transpose()?.unwrap_or(32);
    let width: u32 = args.next().map(|v| v.parse()).transpose()?.unwrap_or(480);
    let millis = args.next().map(|v| v.parse()).transpose()?.unwrap_or(1520);
    if !(32..=4096).contains(&width) || samples == 0 {
        return Err("expected 32..4096 pixels and a positive sample count".into());
    }
    let scene = burner()?;
    let camera = Camera {
        eye: vec3(1.15, 1.44, 4.1),
        target: vec3(0.08, 0.845, 0.),
        projection: Projection::Perspective {
            fov_y: 34_f32.to_radians(),
        },
        ..Default::default()
    };
    // A second independent grid fills the base of the frame with cool mist.
    let mist = VolumeGrid::from_fn(
        vec3(-1.4, -0.25, -1.4),
        vec3(1.4, 0.35, 1.4),
        [48, 16, 48],
        VolumeMedium {
            scattering: 0.075,
            phase: Phase::Rayleigh,
            ..Default::default()
        },
        |p| ((-8. * (p.y + 0.25)) - (p.x * p.x + p.z * p.z) * 2.).exp(),
    )?;
    let tracer = PathTracer {
        samples,
        bounces: 2,
        seed: 73,
    };
    let hot = plume(Duration::from_millis(millis))?;
    let mut frame = Frame::new(width, width * 5 / 4)?;
    frame.enable_linear();
    let backend = args.next().unwrap_or_else(|| "cpu".into());
    let start = std::time::Instant::now();
    match backend.as_str() {
        "cpu" => tracer
            .prepare(&scene)
            .with_volume(hot)
            .with_volume(mist)
            .render(&camera, &mut frame),
        #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
        "gpu" | "ray-query" => {
            use ironshot::{Renderer, gpu::trace::GpuPathTracer};
            let mut shot = if backend == "gpu" {
                GpuPathTracer::headless(tracer.samples, tracer.bounces)?
            } else {
                GpuPathTracer::headless_with_ray_query(tracer.samples, tracer.bounces)?
            };
            println!(
                "Adapter {:?}, hardware queries {}",
                shot.adapter_name(),
                shot.uses_ray_query()
            );
            shot.seed = tracer.seed;
            shot.set_volumes(&[hot, mist])?;
            shot.render_frame(&scene, &camera, &mut frame)?;
        }
        _ => {
            return Err(
                "expected cpu, gpu or ray-query (GPU modes require --features gpu on native)"
                    .into(),
            );
        }
    }
    println!(
        "{backend} render took {:.3}s",
        start.elapsed().as_secs_f64()
    );
    Denoiser::new(1).spatial(&mut frame, &scene, &camera)?;
    PostProcess {
        bloom: 0.18,
        vignette: 0.26,
        ..Default::default()
    }
    .apply(&mut frame, &scene.lighting, 0)?;
    if let Some(path) = path {
        #[cfg(feature = "cli")]
        {
            let file = std::io::BufWriter::new(std::fs::File::create(path)?);
            let mut encoder = png::Encoder::new(file, frame.width(), frame.height());
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(frame.rgba())?;
        }
        #[cfg(not(feature = "cli"))]
        return Err(format!("PNG output to {path} requires the cli feature").into());
    }
    println!(
        "Rendered {} × {} at {samples} samples, t = {millis} ms",
        frame.width(),
        frame.height()
    );
    Ok(())
}

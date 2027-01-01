//! Compare indirect lighting with the same final sample count.
//! Left uses BSDF sampling. Right adds an independent training pass.
//!
//! cargo run --release --no-default-features --example guiding -- bounce.ppm 32
//!
//! Native GPU comparison with a separately seeded, unguided reference.
//! Arguments are output file, test spp, backend, reference spp.
//! The finite reference contributes noise to both errors. Increase its
//! sample count (up to 4096) to check convergence.
//!
//! cargo run --release --no-default-features --features gpu --example guiding -- bounce-gpu.ppm 32 gpu 1024

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, PathTracer, Projection, Scene, geometry,
    glam::{DVec3, Mat4, Vec3, vec3},
    trace::Guiding,
};
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    time::Instant,
};

fn bounce() -> Result<(Scene, Camera), Box<dyn Error>> {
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
    Ok((scene, camera))
}

fn cpu(
    scene: &Scene,
    camera: &Camera,
    tracer: PathTracer,
    options: Guiding,
) -> Result<[Frame; 2], Box<dyn Error>> {
    let mut left = Frame::new(224, 152)?;
    left.enable_linear();
    let mut right = left.clone();
    let start = Instant::now();
    let prepared = tracer.prepare(scene);
    let built = start.elapsed();
    prepared.render(camera, &mut left);
    let ordinary = start.elapsed() - built;
    let train = Instant::now();
    let guided = prepared.with_guiding(camera, right.aspect(), options);
    let training = train.elapsed();
    guided.render(camera, &mut right);
    let total = train.elapsed();
    println!(
        "Shared build {built:.2?}, ordinary {ordinary:.2?}, guided {total:.2?} including {training:.2?} training"
    );
    println!(
        "Training paths {}   Active cells {}",
        options.paths,
        guided.guiding_cells()
    );
    Ok([left, right])
}

fn mean(frame: &Frame) -> DVec3 {
    let pixels = frame.linear().unwrap();
    pixels.iter().map(|p| p.as_dvec3()).sum::<DVec3>() / pixels.len() as f64
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
fn gpu(
    scene: &Scene,
    camera: &Camera,
    tracer: PathTracer,
    options: Guiding,
    reference_spp: u32,
) -> Result<[Frame; 2], Box<dyn Error>> {
    use ironshot::{Renderer, gpu::trace::GpuPathTracer};

    if tracer.samples == 0 || tracer.samples >= reference_spp || reference_spp > 4096 {
        return Err("expected 1 <= test spp < reference spp <= 4096".into());
    }
    let mut reference = Frame::new(192, 128)?;
    reference.enable_linear();
    let mut left = reference.clone();
    let mut right = reference.clone();
    let mut renderer = GpuPathTracer::headless(1, tracer.bounces)?;
    renderer.guiding = None;
    println!(
        "GPU {}   192 × 128",
        renderer.adapter_name().unwrap_or("unknown")
    );

    // Warm pipelines and allocate the BVH and readback buffers outside the
    // timed runs. render_frame resets accumulation on every call.
    renderer.render_frame(scene, camera, &mut reference)?;
    // Compile the guided pipeline too, then discard the warm-up guide by
    // changing the seed. The measured training run starts with an empty cache.
    renderer.guiding = Some(options);
    renderer.render_frame(scene, camera, &mut reference)?;
    renderer.guiding = None;
    renderer.seed = 0x9e37_79b9;
    renderer.samples = reference_spp;
    let start = Instant::now();
    renderer.render_frame(scene, camera, &mut reference)?;
    let elapsed = start.elapsed();
    println!(
        "Unguided reference {reference_spp} spp   seed {}   {elapsed:.2?}   mean linear RGB {:.6}",
        renderer.seed,
        mean(&reference)
    );

    // Equal final sample budgets and matched seeds for the two estimators.
    // Both timings include readback. Only the second includes CPU training.
    renderer.seed = tracer.seed;
    renderer.samples = tracer.samples;
    let start = Instant::now();
    renderer.render_frame(scene, camera, &mut left)?;
    let ordinary = start.elapsed();
    renderer.guiding = Some(options);
    let start = Instant::now();
    renderer.render_frame(scene, camera, &mut right)?;
    let guided = start.elapsed();
    let start = Instant::now();
    renderer.render_frame(scene, camera, &mut right)?;
    let reused = start.elapsed();
    println!("Repeated view with frozen guide and fresh accumulation {reused:.2?}");
    let cells = renderer.guiding_cells();
    if cells == 0 {
        return Err("training yielded no active cells".into());
    }
    println!(
        "Test {} spp   seed {}   ordinary {ordinary:.2?}   guided {guided:.2?} including {} training paths ({cells} cells)",
        tracer.samples, tracer.seed, options.paths
    );
    // Measure every linear RGB component before tone mapping or quantization.
    let target = reference.linear().unwrap();
    let rmse = |frame: &Frame| {
        let sum = frame
            .linear()
            .unwrap()
            .iter()
            .zip(target)
            .map(|(a, b)| a.as_dvec3().distance_squared(b.as_dvec3()))
            .sum::<f64>();
        (sum / (3 * target.len()) as f64).sqrt()
    };
    let baseline = rmse(&left);
    let trained = rmse(&right);
    if !baseline.is_finite() || baseline == 0.0 || !trained.is_finite() {
        return Err("non-finite linear RGB or zero baseline error".into());
    }
    println!(
        "Linear RGB RMSE   ordinary {baseline:.6}   guided {trained:.6}   reduction {:.2}%",
        100.0 * (1.0 - trained / baseline)
    );
    Ok([left, right])
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "bounce.ppm".into());
    let tracer = PathTracer {
        samples: args.next().as_deref().unwrap_or("32").parse()?,
        bounces: 1,
        seed: 53,
    };
    let options = Guiding {
        paths: 131_072,
        cell_size: 0.25,
        strength: 0.8,
    };
    let (scene, camera) = bounce()?;
    let [left, right] = match args.next().as_deref().unwrap_or("cpu") {
        "cpu" => cpu(&scene, &camera, tracer, options)?,
        #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
        "gpu" => {
            let reference_spp = args.next().as_deref().unwrap_or("1024").parse()?;
            gpu(&scene, &camera, tracer, options, reference_spp)?
        }
        _ => return Err("expected cpu or gpu (native builds with --features gpu)".into()),
    };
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

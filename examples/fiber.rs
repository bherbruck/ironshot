//! Macro study of three interleaved fibre bundles.
//! `cargo run --release --example fiber -- braid.png 32`
use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, Mesh, PathTracer, Projection, Scene,
    geometry::{self, StrandOptions, StrandPoint, StrandProfile},
    glam::{Vec3, vec3},
    hair::Fiber,
    post::PostProcess,
};
use std::{error::Error, f32::consts::TAU};

fn lock(index: usize) -> Result<Mesh, geometry::GeometryError> {
    let mut curves = Vec::new();
    for i in 0..93 {
        let s = i as f32 / 92. * 2. - 1.;
        let phase = i as f32 * 2.39996 + 0.56 * (i as f32 * 8.39).cos();
        let points: [_; 45] = std::array::from_fn(|j| {
            let x = j as f32 * 0.1 - 2.2;
            let t = 2.05 * x + TAU * index as f32 / 3. + s * 0.24;
            let twist = 0.48 * (1.5 * x + phase * 0.015).sin();
            let wave = 0.014 * (phase + 4. * x).sin() + 0.012 * (10. * s + 4.2 * x).cos();
            let y = 0.52 * t.sin() + 0.095 * x + 0.32 * s * twist.cos() + wave;
            let z = 0.31 * t.cos()
                + 0.28 * s * twist.sin()
                + 0.105 * (1. - s * s)
                + 0.023 * (phase - 3. * x).cos();
            StrandPoint {
                position: vec3(x, y, z),
                radius: 0.0071 + 0.0011 * phase.sin(),
            }
        });
        curves.push(points);
    }
    let paths = curves.iter().map(|p| p.as_slice()).collect::<Vec<_>>();
    geometry::strands(
        &paths,
        StrandOptions {
            steps: 2,
            profile: StrandProfile::Tube { sides: 6 },
            wide: Vec3::Y,
        },
    )
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next();
    let samples = args.next().map(|v| v.parse()).transpose()?.unwrap_or(16);
    let width: u32 = args.next().map(|v| v.parse()).transpose()?.unwrap_or(720);
    if !(32..=4096).contains(&width) || samples == 0 {
        return Err("expected 32..4096 pixels and a positive sample count".into());
    }
    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.005, 0.008, 0.014);
    scene.lighting.ambient = vec3(0.20, 0.23, 0.29);
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(-0.35, 0.75, 1.), vec3(15.6, 12.6, 10.2)),
        DirectionalLight::new(vec3(0.28, -0.7, 0.6), vec3(3.4, 4.3, 5.6)),
        DirectionalLight::new(vec3(0.12, 0.22, -1.), vec3(0.64, 0.60, 0.51)),
    ];
    let fibers = [
        Fiber {
            absorption: vec3(3., 1.01, 0.78),
            longitudinal: 0.225,
            ..Default::default()
        },
        Fiber {
            longitudinal: 0.21,
            ..Fiber::melanin(0.13, 1.5)
        },
        Fiber {
            absorption: vec3(0.25, 0.33, 0.47),
            longitudinal: 0.225,
            ..Default::default()
        },
    ];
    for (i, model) in fibers.iter().enumerate() {
        scene.push(Instance::new(
            lock(i)?,
            Material {
                albedo: model.bundle_color(),
                ..Default::default()
            },
        ));
    }
    scene.validate()?;
    let camera = Camera {
        eye: Vec3::Z * 4.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 1.98 },
        ..Default::default()
    };
    let mut frame = Frame::new(width, width * 5 / 8)?;
    frame.enable_linear();
    let mut shot = PathTracer {
        samples,
        bounces: 2,
        seed: 14,
    }
    .prepare(&scene);
    for (index, model) in fibers.into_iter().enumerate() {
        shot = shot.with_fiber(index, model)?;
    }
    shot.render(&camera, &mut frame);
    PostProcess {
        vignette: 0.225,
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
        "Rendered {} × {} at {samples} samples",
        frame.width(),
        frame.height()
    );
    Ok(())
}

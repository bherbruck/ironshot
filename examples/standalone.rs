//! cargo run --no-default-features --example standalone
//! cargo run --no-default-features --features gpu --example standalone -- --gpu

use std::{error::Error, f32::consts::TAU, time::Duration};

use bloodshot::{
    Camera, Frame, Instance, Material, Rasterizer, Renderer, Scene,
    animation::{Channel, Ease, FrameRate, Keyframe},
    geometry,
    glam::{Mat4, Vec2, vec3},
};

fn main() -> Result<(), Box<dyn Error>> {
    if std::env::args().any(|arg| arg == "--gpu") {
        #[cfg(feature = "gpu")]
        return animate(&mut bloodshot::gpu::GpuRenderer::headless()?);
        #[cfg(not(feature = "gpu"))]
        return Err("rebuild with --features gpu to use --gpu".into());
    }
    animate(&mut Rasterizer::default())
}

fn animate(renderer: &mut dyn Renderer) -> Result<(), Box<dyn Error>> {
    // Extrude a three-lobed cam once. Only its transform changes per frame.
    let profile: Vec<_> = (0..96)
        .map(|i| {
            let angle = TAU * i as f32 / 96.0;
            Vec2::from_angle(angle) * (1.0 + 0.24 * (3.0 * angle).cos())
        })
        .collect();
    let cam = geometry::extrude(&profile, 0.35)?;
    let brass = Material {
        albedo: vec3(0.82, 0.53, 0.14),
        metallic: 0.85,
        ..Default::default()
    };
    let mut scene = Scene::default();
    let id = scene.push(Instance::new(cam, brass));
    let mut frame = Frame::new(321, 241)?;
    let camera = Camera::default();
    let fps = FrameRate::new(24, 1)?;
    let angle = Channel::new([
        Keyframe::new(Duration::ZERO, 0.0).with_ease(Ease::Smooth),
        Keyframe::new(Duration::from_secs(1), TAU).with_ease(Ease::Smooth),
    ])?;

    // Sample absolute times so the host can seek or skip frames.
    for index in [0, 6, 12, 18, 24] {
        let radians = angle.sample(fps.time(index));
        scene.instances[0].transform = Mat4::from_rotation_z(radians);
        renderer.render_frame(&scene, &camera, &mut frame)?;

        // A GUI can upload frame.rgba() directly and use pick() for interaction.
        let hit = frame
            .pick(frame.width() / 2, frame.height() / 2)
            .ok_or("cam missed the center")?;
        assert_eq!(hit.id, id);
        let pixels = frame.ids().iter().filter(|&&key| key == id).count();
        println!(
            "frame {index:2}  angle {radians:.3} rad  {pixels} pixels  center face {}  depth {:.5}",
            hit.face, hit.depth
        );
    }
    Ok(())
}

//! Silent robot puppet. A timed transcript drives the face while the hand
//! follows a model-space target. Run with the default CLI feature to export
//! the animation using `cargo run --release --example character -- wave.gif`.

use ironshot::{
    Camera, Frame, Instance, Material, Rasterizer, Scene, Studio, Transform,
    animation::{
        FrameRate,
        rig::{IkTarget, Joint, Skeleton},
        viseme::{Control, FaceBinding, Options, TimedWord, Viseme, VisemeTrack},
    },
    geometry,
    glam::{Mat4, Quat, Vec3, vec3},
};
use std::{error::Error, f32::consts::TAU, sync::Arc, time::Duration};

fn joint(parent: usize, translation: Vec3) -> Joint {
    Joint {
        parent: Some(parent),
        bind: Transform {
            translation,
            ..Default::default()
        },
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let ms = Duration::from_millis;
    let fps = FrameRate::new(25, 1)?;
    let words = [
        ("Move", 240, 690),
        ("the", 800, 980),
        ("blue", 1050, 1440),
        ("part.", 1580, 1980),
    ];
    let speech = VisemeTrack::from_words(
        words.map(|(text, a, b)| TimedWord {
            text,
            start: ms(a),
            end: ms(b),
        }),
        Options {
            blink_interval: ms(1200),
            ..Default::default()
        },
    )?;
    let rig = Skeleton::new([
        Joint::default(),
        joint(0, vec3(-0.42, 0.28, 0.)),   // head
        joint(1, vec3(0., 0.06, 0.31)),    // eyes
        joint(1, vec3(0., -0.115, 0.31)),  // mouth
        joint(0, vec3(-0.105, -0.26, 0.)), // shoulder
        joint(4, Vec3::X * 0.62),          // elbow
        joint(5, Vec3::X * 0.65),          // wrist
    ])?;
    let base = rig.bind_pose()?;
    let mut bindings = vec![FaceBinding {
        joint: 2,
        control: Control::Blink,
        scale: vec3(0., -0.91, 0.),
        ..Default::default()
    }];
    // Relative width and aperture for each mouth shape, in Viseme::ALL order.
    let shapes = [
        (1., 1.),
        (1., 0.4),
        (0.92, 1.4),
        (1., 2.),
        (1., 1.8),
        (0.75, 1.7),
        (1.32, 2.),
        (1.14, 3.),
        (1., 4.),
        (0.7, 3.8),
        (0.48, 2.6),
        (1.1, 1.),
    ];
    for (control, (w, h)) in Viseme::ALL.into_iter().zip(shapes) {
        bindings.push(FaceBinding {
            joint: 3,
            control: Control::Mouth(control),
            scale: vec3(w - 1., h - 1., 0.),
            ..Default::default()
        });
    }

    let mut scene = Scene::default();
    scene.lighting.studio = Some(Studio {
        intensity: 0.35,
        rotation: 0.6,
    });
    let shell = Material::plastic(vec3(0.69, 0.8, 0.92));
    let blue = Material::anodized(vec3(0.025, 0.24, 0.64));
    let orange = Material::plastic(vec3(0.94, 0.245, 0.03));
    let dark = Material::rubber();
    let led = Material {
        emission: vec3(0.05, 1.9, 2.9),
        ..dark
    };
    let ball = Arc::new(geometry::sphere(1., 32, 16)?);
    let mut attachments = Vec::new();
    let mut part = |id: usize, offset: Vec3, size: Vec3, material| {
        scene.push(Instance::new(ball.clone(), material));
        attachments.push((id, Mat4::from_translation(offset) * Mat4::from_scale(size)));
    };
    part(1, Vec3::ZERO, vec3(0.57, 0.43, 0.28), shell);
    part(1, vec3(0., 0., 0.125), vec3(0.50, 0.35, 0.175), dark);
    for side in [-1., 1.] {
        part(
            1,
            vec3(side * 0.555, 0., 0.),
            vec3(0.076, 0.146, 0.115),
            orange,
        );
        part(
            2,
            vec3(side * 0.175, 0., -0.02),
            vec3(0.044, 0.074, 0.022),
            led,
        );
    }
    part(3, Vec3::ZERO, vec3(0.107, 0.017, 0.012), led);
    part(0, vec3(-0.42, -0.398, 0.), vec3(0.366, 0.345, 0.238), blue);
    part(0, vec3(-0.42, -0.408, 0.23), Vec3::splat(0.047), orange);
    for (id, length) in [(4, 0.62), (5, 0.65)] {
        part(id, Vec3::ZERO, Vec3::splat(0.106), blue);
        part(
            id,
            Vec3::X * length * 0.5,
            vec3(length * 0.49, 0.071, 0.071),
            shell,
        );
    }
    part(6, Vec3::ZERO, Vec3::splat(0.098), blue);
    part(6, Vec3::Y * 0.125, vec3(0.125, 0.123, 0.068), orange);
    for i in [-1., 0., 1.] {
        part(
            6,
            vec3(i * 0.087, 0.247, 0.),
            vec3(0.034, 0.106 - i.abs() * 0.02, 0.041),
            orange,
        );
    }

    let mut frame = Frame::new(480, 360)?;
    let mut raster = Rasterizer::default();
    let camera = Camera {
        eye: vec3(0., 0., 3.),
        target: Vec3::ZERO,
        ..Default::default()
    };
    #[cfg(feature = "cli")]
    let mut gif = if let Some(path) = std::env::args_os().nth(1) {
        let mut encoder = gif::Encoder::new(std::fs::File::create(path)?, 480, 360, &[])?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        Some(encoder)
    } else {
        None
    };
    let frames = fps.frames_for(ms(2400));
    for index in 0..frames {
        let time = fps.time(index);
        let phase = TAU * index as f32 / frames as f32;
        let wave = (phase * 3.).sin();
        let face = speech.sample(time).apply(&base, &bindings)?;
        let pose = face.solve_ik(
            4,
            6,
            IkTarget {
                position: vec3(0.72 + wave * 0.15, 0.29 + 0.12 * phase.cos(), 0.09),
                rotation: Some(Quat::from_rotation_z(-0.4 * wave)),
                pole: Some(vec3(1., -1., 0.)),
                softness: 0.12,
                ..Default::default()
            },
        )?;
        for (instance, &(id, offset)) in scene.instances.iter_mut().zip(&attachments) {
            instance.transform = pose.joint_matrices()[id] * offset;
        }
        raster.render(&scene, &camera, &mut frame);
        #[cfg(feature = "cli")]
        if let Some(encoder) = &mut gif {
            let mut image = gif::Frame::from_rgba_speed(480, 360, &mut frame.rgba().to_owned(), 15);
            image.delay = 4;
            encoder.write_frame(&image)?;
        }
    }
    println!(
        "Rendered {frames} frames with {} mouth cues",
        speech.cues().len()
    );
    Ok(())
}

//! Sweep a brush over a workpiece. Render a full cycle with the default CLI
//! feature and the command `cargo run --release --example hair -- brush.gif`.

use ironshot::{
    Camera, Frame, Instance, Material, Rasterizer, Scene, Studio,
    geometry::{self, StrandOptions, StrandPoint},
    glam::{Mat4, Quat, Vec3, vec3},
    hair::{Collider, Groom},
};
use std::{error::Error, f32::consts::TAU};

const WIDTH: u16 = 480;
const HEIGHT: u16 = 320;
const FRAMES: usize = 40;

fn main() -> Result<(), Box<dyn Error>> {
    let guides: Vec<_> = (0..72)
        .map(|i| {
            let x = (i % 24) as f32 - 11.5;
            let z = (i / 24) as f32 - 1.;
            std::array::from_fn::<_, 11, _>(|j| {
                let t = j as f32 / 10.;
                StrandPoint {
                    position: vec3(0.003 * x + 0.004 * t, 0.048 * (1. - t), 0.003 * z),
                    radius: 0.0013 - 0.00048 * t,
                }
            })
        })
        .collect();
    let paths: Vec<_> = guides.iter().map(|g| g.as_slice()).collect();
    let mut brush = Groom::new(&paths)?;
    let rest: Vec<_> = brush.roots().collect();
    let mut roots = rest.clone();
    brush.settings.wind = vec3(0.2, 0., 0.05);
    brush.settings.substeps = 12;
    brush.settings.bend_compliance = 0.000012;
    brush.colliders.push(Collider::Plane {
        normal: Vec3::Y,
        offset: 0.,
    });

    let mut scene = Scene::default();
    scene.lighting.studio = Some(Studio {
        intensity: 0.45,
        rotation: 0.5,
    });
    let mesh = StrandOptions {
        steps: 2,
        ..Default::default()
    };
    scene.push(Instance::new(
        brush.mesh(mesh)?,
        Material::plastic(vec3(0.96, 0.41, 0.08)),
    ));
    scene.push(Instance::new(
        geometry::cuboid(vec3(0.078, 0.016, 0.016))?,
        Material::anodized(vec3(0.02, 0.21, 0.37)),
    ));
    scene.push(
        Instance::new(
            geometry::cuboid(vec3(0.185, 0.009, 0.09))?,
            Material::brushed_aluminum(),
        )
        .with_transform(Mat4::from_translation(vec3(0., -0.0045, 0.))),
    );
    let camera = Camera {
        eye: vec3(0.079, 0.086, 0.16),
        target: vec3(0., 0.025, 0.),
        ..Default::default()
    };
    let mut frame = Frame::new(WIDTH.into(), HEIGHT.into())?;
    let mut raster = Rasterizer::default();
    #[cfg(feature = "cli")]
    let mut gif = if let Some(path) = std::env::args_os().nth(1) {
        let mut encoder = gif::Encoder::new(std::fs::File::create(path)?, WIDTH, HEIGHT, &[])?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        Some(encoder)
    } else {
        None
    };

    // Pre-roll one cycle before recording to let the fibres settle.
    let pivot = vec3(0., 0.048, 0.);
    for i in 0..2 * FRAMES {
        let phase = TAU * (i % FRAMES) as f32 / FRAMES as f32;
        let center = pivot + vec3(0.032 * phase.sin(), -0.002 + 0.002 * phase.cos(), 0.);
        let rotation = Quat::from_rotation_z(0.14 * phase.cos());
        for (root, bind) in roots.iter_mut().zip(&rest) {
            root.position = center + rotation * (bind.position - pivot);
            root.rotation = rotation;
        }
        brush.step_to(0.04, &roots)?;
        if i < FRAMES {
            continue;
        }
        scene.instances[0].mesh = brush.mesh(mesh)?.into();
        scene.instances[1].transform =
            Mat4::from_rotation_translation(rotation, center + rotation * vec3(0., 0.007, 0.));
        raster.render(&scene, &camera, &mut frame);
        #[cfg(feature = "cli")]
        if let Some(encoder) = &mut gif {
            let mut image =
                gif::Frame::from_rgba_speed(WIDTH, HEIGHT, &mut frame.rgba().to_owned(), 15);
            image.delay = 4;
            encoder.write_frame(&image)?;
        }
    }
    println!(
        "Rendered {FRAMES} frames with {} animated bristles",
        roots.len()
    );
    Ok(())
}

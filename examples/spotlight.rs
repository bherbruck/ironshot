//! A desktop gyroscope in a warm pool of light with a cool rim.
//! cargo run --release --example spotlight -- spotlight.png

use ironshot::{
    Camera, Frame, Instance, Material, PathTracer, Renderer, Scene, geometry,
    glam::{Mat4, Vec3, vec2, vec3},
    shading::{PunctualLight, Spot},
};
use std::{error::Error, f32::consts::FRAC_PI_2};

fn main() -> Result<(), Box<dyn Error>> {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = vec3(0.044, 0.055, 0.085);
    let hub = vec3(0., 1.28, 0.);
    let mut key = PunctualLight::point(vec3(-1.8, 4.4, 2.3), vec3(145., 87., 39.));
    key.spot = Some(Spot {
        direction: (0.4 * hub - key.position).normalize(),
        inner: 0.23,
        outer: 0.5,
    });
    let mut rim = PunctualLight::point(vec3(2.3, 2.4, -1.6), vec3(9., 45., 118.));
    rim.range = Some(5.);
    scene.lighting.punctual = vec![key, rim];
    let graphite = Material {
        roughness: 0.62,
        ..Material::plastic(vec3(0.05, 0.056, 0.08))
    };
    let brass = Material {
        albedo: vec3(0.92, 0.61, 0.22),
        roughness: 0.36,
        metallic: 0.8,
        ..Default::default()
    };
    scene.push(Instance::new(
        geometry::cyclorama(16., 6., -3., 1., 8.)?,
        graphite,
    ));
    let base = geometry::lathe_profile(
        &[
            vec2(0., 0.),
            vec2(0.58, 0.),
            vec2(0.63, 0.05),
            vec2(0.63, 0.15),
            vec2(0.59, 0.19),
            vec2(0.24, 0.19),
            vec2(0.15, 0.28),
            vec2(0.15, 0.38),
            vec2(0., 0.38),
        ],
        96,
        28.,
    )?;
    scene.push(Instance::new(base, graphite));
    let trim = geometry::torus(0.63, 0.012, 96, 10)?;
    scene.push(Instance::new(trim, brass).with_transform(Mat4::from_translation(0.09 * Vec3::Y)));

    let center = Mat4::from_translation(hub);
    let fixed = center * Mat4::from_rotation_x(FRAC_PI_2);
    let swivel = Mat4::from_rotation_y(-0.86);
    let tilt = Mat4::from_rotation_z(-0.55);
    for (radius, thickness, pose, material) in [
        (0.96, 0.05, fixed, brass),
        (
            0.79,
            0.054,
            center * swivel * Mat4::from_rotation_x(FRAC_PI_2),
            Material::brushed_aluminum(),
        ),
        (0.59, 0.11, center * swivel * tilt, brass),
    ] {
        scene.push(
            Instance::new(geometry::torus(radius, thickness, 128, 24)?, material)
                .with_transform(pose),
        );
    }
    let axle = geometry::cylinder(0.042, 1.55, 32)?;
    scene.push(Instance::new(axle, brass).with_transform(center * swivel * tilt));
    for angle in [0., FRAC_PI_2] {
        let spoke = geometry::cylinder(0.025, 1.1, 20)?;
        let pose = center
            * swivel
            * tilt
            * Mat4::from_rotation_y(angle)
            * Mat4::from_rotation_z(FRAC_PI_2);
        scene.push(Instance::new(spoke, brass).with_transform(pose));
    }
    let core = geometry::sphere(0.31, 96, 48)?;
    scene.push(
        Instance::new(core, Material::plastic(vec3(0.62, 0.69, 0.75))).with_transform(center),
    );
    for sign in [-1., 1.] {
        let pin = geometry::cylinder(0.08, 0.24, 32)?;
        let mount = center * Mat4::from_translation(sign * 0.89 * Vec3::Y);
        scene.push(Instance::new(pin, Material::steel()).with_transform(mount));
    }
    let camera = Camera {
        eye: vec3(1.45, 2.66, 4.3),
        target: 0.88 * hub,
        ..Default::default()
    };
    let mut frame = Frame::new(768, 480)?;
    PathTracer {
        samples: 16,
        bounces: 0,
        seed: 4,
    }
    .render_frame(&scene, &camera, &mut frame)?;
    #[cfg(feature = "import")]
    image::save_buffer(
        std::env::args_os()
            .nth(1)
            .unwrap_or_else(|| "spotlight.png".into()),
        frame.rgba(),
        frame.width(),
        frame.height(),
        image::ColorType::Rgba8,
    )?;
    Ok(())
}

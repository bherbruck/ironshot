//! Trace a glass and metal study once and write additive lighting AOVs.
//! cargo run --release --example lighting_passes -- layers.exr 32

use ironshot::{
    Camera, Frame, Instance, Material, PathTracer, Scene, geometry,
    glam::{Mat4, Vec3, vec3},
    shading::{AreaLight, PunctualLight},
    trace::passes::LightPass,
};
use std::{error::Error, sync::Arc};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "layers.exr".into());
    let samples = args.next().as_deref().unwrap_or("32").parse()?;
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.background = vec3(0.035, 0.05, 0.08);
    scene.lighting.ambient = vec3(0.07, 0.10, 0.15);
    scene.lighting.areas.push(AreaLight::new(
        vec3(-1.0, 3.2, 0.0),
        Vec3::X * 2.5,
        Vec3::Z * 2.0,
        Vec3::splat(8.0),
    ));
    scene.lighting.punctual.push(PunctualLight::point(
        vec3(2.0, 2.0, 1.0),
        vec3(3.0, 1.3, 0.45),
    ));
    let floor = geometry::cuboid(vec3(10., 0.1, 6.))?;
    scene.push(
        Instance::new(floor, Material::srgb([137, 142, 148]))
            .with_transform(Mat4::from_translation(-0.05 * Vec3::Y)),
    );

    let sphere = Arc::new(geometry::sphere(0.58, 64, 32)?);
    for (x, material) in [
        (-1.35, Material::plastic(vec3(0.05, 0.28, 0.38))),
        (0.0, Material::glass()),
        (1.35, Material::copper()),
    ] {
        scene.push(
            Instance::new(Arc::clone(&sphere), material)
                .with_transform(Mat4::from_translation(vec3(x, 0.58, 0.0))),
        );
    }
    let strip = geometry::cuboid(vec3(4.6, 0.08, 0.08))?;
    let emitter = Material {
        emission: vec3(4.0, 1.5, 0.35),
        ..Default::default()
    };
    scene.push(
        Instance::new(strip, emitter).with_transform(Mat4::from_translation(vec3(0.0, 0.45, -1.2))),
    );
    let camera = Camera {
        eye: vec3(0.0, 1.6, 4.0),
        target: vec3(0.0, 0.65, 0.0),
        ..Default::default()
    };
    scene.validate()?;
    let mut frame = Frame::new(320, 180)?;
    let prepared = PathTracer {
        samples,
        bounces: 5,
        seed: 19,
    }
    .prepare(&scene);
    let lights = prepared.render_lighting(&camera, &mut frame, None)?;
    for pass in LightPass::ALL {
        let total = lights.pixels().iter().map(|p| p[pass]).sum::<Vec3>();
        let mean = total / lights.pixels().len() as f32;
        println!("{:10}  {mean:.5}", pass.name());
    }
    let error = lights
        .pixels()
        .iter()
        .zip(frame.linear().unwrap())
        .map(|(p, rgb)| (p.beauty() - *rgb).abs().max_element())
        .fold(0.0_f32, f32::max);
    println!("Maximum RGB reconstruction error {error:e}");

    #[cfg(feature = "cycles")]
    {
        use ironshot::trace::passes::{Multilayer, Passes, View};
        let geometry = Passes::render(
            [frame.width(), frame.height()],
            View::new(&scene, &camera),
            None,
            None,
            &[],
            8,
        )?;
        let mut output = Multilayer::new(&frame, &geometry)?;
        output.lighting(&lights)?;
        output.write(&path)?;
        println!("Wrote {path}");
    }
    #[cfg(not(feature = "cycles"))]
    println!("Enable the cycles feature to write {path} with the native EXR writer.");
    Ok(())
}

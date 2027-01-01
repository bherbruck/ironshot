//! Two probes on parallel paths. One passes through a machined collar,
//! the other drives its rim into a tumble. All motion comes from the solver.
//! Run with `-- collar.gif` or `-- collar.png 12` for a selected frame.

use ironshot::{
    Camera, Exposure, Frame, Instance, Material, Rasterizer, Scene, Studio, geometry,
    glam::{Mat4, Vec3, vec2, vec3},
    rigid::{Body, CcdOptions, Shape, World},
};
use std::{error::Error, f32::consts::TAU, sync::Arc, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const FRAMES: u64 = 22;
const LEAD_IN: u64 = 3;

fn assembly() -> Result<(Scene, World)> {
    let mut world = World::default();
    world.gravity = Vec3::ZERO;
    world.floor = None;
    world.ccd = Some(CcdOptions::default());
    world.ticks_per_second = 100;

    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.009, 0.016, 0.029);
    scene.lighting.studio = Some(Studio {
        intensity: 0.53,
        rotation: 0.62,
    });
    let profile = [
        (0.37, -0.08),
        (0.40, -0.11),
        (0.86, -0.11),
        (0.90, -0.07),
        (0.90, 0.07),
        (0.86, 0.11),
        (0.40, 0.11),
        (0.37, 0.08),
        (0.37, -0.08),
    ]
    .map(|(r, y)| vec2(r, y));
    let collar = geometry::lathe_profile(&profile, 64, 30.)?;
    scene.push(Instance::new(collar, Material::brushed_aluminum()));
    let mut body = world.mesh_body(&scene.instances[0], 2.1)?;
    body.restitution = 0.85;
    body.velocity = Vec3::Y * 0.17;
    let id = world.attach(&scene.instances[0], body)?;

    // Thin cosmetic markings share the exact same pose as the solid.
    let graphite = Material::anodized(vec3(0.058, 0.102, 0.16));
    let amber = Material::anodized(vec3(0.92, 0.31, 0.022));
    let mut decal = |instance| -> Result<()> {
        scene.push(instance);
        world.bind(id, scene.instances.last().unwrap())?;
        Ok(())
    };
    for (r, thickness, height, finish) in [
        (0.899, 0.013, 0., graphite),
        (0.46, 0.018, 0.105, graphite),
        (0.49, 0.005, 0.109, amber),
        (0.74, 0.005, 0.109, graphite),
        (0.848, 0.006, 0.109, graphite),
    ] {
        decal(
            Instance::new(geometry::torus(r, thickness, 96, 8)?, finish)
                .with_transform(Mat4::from_translation(Vec3::Y * height)),
        )?;
    }
    let mark = Arc::new(geometry::cuboid(vec3(0.016, 0.003, 0.056))?);
    for i in 0..72 {
        let matrix = Mat4::from_rotation_y(TAU * i as f32 / 72.)
            * Mat4::from_translation(vec3(0., 0.111, 0.802))
            * Mat4::from_scale(if i % 6 == 0 {
                Vec3::ONE
            } else {
                vec3(0.48, 1., 0.5)
            });
        decal(
            Instance::new(mark.clone(), if i % 6 == 0 { amber } else { graphite })
                .with_transform(matrix),
        )?;
    }
    for (x, y, color) in [
        (-0.07, 1.55, vec3(0.012, 0.63, 0.86)),
        (0.62, 1.48, vec3(1.0, 0.13, 0.008)),
    ] {
        let radius = 0.135;
        let probe = Body {
            position: vec3(x, y, 0.),
            shape: Shape::Sphere { radius },
            velocity: -2.9 * Vec3::Y,
            restitution: 0.85,
            mass: 0.46,
            ..Default::default()
        };
        scene.push(
            Instance::new(geometry::sphere(radius, 48, 28)?, Material::plastic(color))
                .with_transform(probe.matrix()),
        );
        world.attach(scene.instances.last().unwrap(), probe)?;
    }
    Ok((scene, world))
}

fn main() -> Result<()> {
    let (mut scene, world) = assembly()?;
    let mut solver = world.solver()?;
    let camera = Camera {
        eye: vec3(1.22, 2.25, 3.15),
        target: vec3(0., 0.09, 0.),
        ..Default::default()
    };
    let path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let animation = match path
        .as_deref()
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
    {
        Some("gif") => true,
        Some("png") => false,
        _ if path.is_none() => false,
        _ => return Err("supply an output path ending in .gif or .png".into()),
    };
    #[cfg(not(feature = "cli"))]
    if path.is_some() {
        return Err("enable the cli feature to export a render".into());
    }
    let (w, h) = if animation {
        (600u16, 500u16)
    } else {
        (1200, 1000)
    };
    let mut frame = Frame::new(w.into(), h.into())?;
    let mut exposure = Exposure::new(&frame, 2)?;
    let mut renderer = Rasterizer::default();
    #[cfg(feature = "cli")]
    let mut gif = if animation {
        Some(gif::Encoder::new(
            std::fs::File::create(path.as_ref().unwrap())?,
            w,
            h,
            &[],
        )?)
    } else {
        None
    };
    let index = std::env::args()
        .nth(2)
        .map(|s| s.parse::<u64>())
        .transpose()?
        .unwrap_or(12)
        .min(FRAMES - 1)
        + LEAD_IN;
    let range = if animation {
        LEAD_IN..LEAD_IN + FRAMES
    } else {
        index..index + 1
    };

    for i in 0..range.end {
        // Inspect every tick, even if multiple ticks fit in a video frame.
        for tick in (i * 4).saturating_sub(3)..=i * 4 {
            solver.seek(Duration::from_millis(tick * 10))?;
            for hit in solver.impacts().iter().filter(|c| c.normal_impulse > 0.) {
                println!(
                    "{:?} bodies {} and {:?} transferred {:.4} N·s at {:?}",
                    hit.time, hit.a, hit.b, hit.normal_impulse, hit.point
                );
            }
        }
        if i < range.start {
            continue;
        }
        solver.apply(&mut scene)?;
        exposure.render(
            &mut frame,
            &scene.lighting,
            std::iter::once(((), 1.)),
            |(), sample| {
                renderer.render(&scene, &camera, sample);
            },
        );
        #[cfg(feature = "cli")]
        if let Some(gif) = &mut gif {
            let mut image = gif::Frame::from_rgba_speed(w, h, &mut frame.rgba().to_owned(), 12);
            image.delay = 4;
            gif.write_frame(&image)?;
        } else if let Some(path) = &path {
            let mut png = png::Encoder::new(
                std::io::BufWriter::new(std::fs::File::create(path)?),
                w.into(),
                h.into(),
            );
            png.set_color(png::ColorType::Rgba);
            png.set_depth(png::BitDepth::Eight);
            png.write_header()?.write_image_data(frame.rgba())?;
        }
    }

    Ok(())
}

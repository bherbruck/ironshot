//! Form a gridded swatch over a rising CAD die. The scene instance and
//! collision model share one indexed lathe mesh and one animation track.
//! Run with `-- drape.gif` or `-- drape.png 24` for a selected frame.

use ironshot::{
    Camera, Exposure, Frame, Instance, Material, Mesh, Rasterizer, Scene, Studio, Transform,
    animation::{Channel, Keyframe},
    geometry,
    glam::{Mat4, Quat, Vec3, vec2, vec3},
    simulation::{ClothGrid, MeshCollider, Plane, World},
    texture::{Texture, TextureMap, TextureSet},
};
use std::{error::Error, f32::consts::TAU, sync::Arc, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const FRAMES: u64 = 54;
const COLS: u32 = 22;
const ROWS: u32 = 16;

fn time(i: u64) -> Duration {
    Duration::from_millis(i * 40)
}

fn die() -> Result<Mesh> {
    // A revolved die with a quarter-round shoulder and a shallow crown.
    let mut profile = vec![
        vec2(0., 0.24),
        vec2(0.31, 0.24),
        vec2(0.33, 0.26),
        vec2(0.33, 0.395),
    ];
    for i in 1..=6 {
        let t = i as f32 * TAU / 24.;
        profile.push(vec2(0.23 + 0.1 * t.cos(), 0.395 + 0.1 * t.sin()));
    }
    profile.extend([vec2(0.11, 0.512), vec2(0., 0.515)]);
    Ok(geometry::lathe_profile(&profile, 40, 32.)?)
}

fn tooling() -> Result<(Scene, World, Channel<Transform>)> {
    let mesh = Arc::new(die()?);
    let lift = Channel::new((0..FRAMES).map(|i| {
        let phase = TAU * i as f32 / FRAMES as f32;
        let height = 0.135 * (1. - phase.cos());
        Keyframe::new(
            time(i),
            Transform {
                translation: Vec3::Y * height,
                ..Default::default()
            },
        )
    }))?;
    let mut world = World::cloth(ClothGrid {
        cols: COLS,
        rows: ROWS,
        width: 1.21,
        depth: 0.88,
        center: vec3(0.018, 0.83, 0.),
        rotation: Quat::from_rotation_y(0.23),
        bend_compliance: 0.028,
        ..Default::default()
    })?;
    world.damping = 3.2;
    world.ticks_per_second = 125;
    world.iterations = 5;
    world.add_plane(Plane {
        offset: 0.128,
        ..Default::default()
    })?;
    let mut collider = MeshCollider::new(mesh.clone());
    collider.motion = Some(lift.clone());
    collider.friction = 0.58;
    collider.thickness = 0.007;
    collider.solid = true;
    world.add_mesh(collider)?;

    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.007, 0.012, 0.022);
    scene.lighting.studio = Some(Studio {
        intensity: 0.46,
        rotation: 0.62,
    });
    let chrome = Material::brushed_aluminum();
    let graphite = Material::anodized(vec3(0.085, 0.125, 0.18));
    let brass = Material::anodized(vec3(0.79, 0.28, 0.04));
    scene.push(Instance::new(mesh, chrome));
    for (r, h, y, finish) in [
        (0.49, 0.04, 0.02, Material::rubber()),
        (0.50, 0.057, 0.0685, graphite),
        (0.50, 0.008, 0.101, brass),
        (0.48, 0.017, 0.1135, graphite),
        (0.26, 0.054, 0.149, chrome),
        (0.235, 0.024, 0.188, brass),
        (0.21, 0.05, 0.225, graphite),
    ] {
        scene.push(
            Instance::new(geometry::cylinder(r, h, 64)?, finish)
                .with_transform(Mat4::from_translation(Vec3::Y * y)),
        );
    }
    let bolt = Arc::new(geometry::cylinder(0.021, 0.012, 6)?);
    for index in 0..14 {
        let t = TAU * index as f32 / 14.;
        let offset = vec3(t.cos() * 0.419, 0.128, t.sin() * 0.419);
        scene.push(
            Instance::new(bolt.clone(), chrome).with_transform(Mat4::from_translation(offset)),
        );
    }
    // The piston spans the variable gap between the base and the die.
    scene.push(Instance::new(geometry::cylinder(0.177, 1., 64)?, chrome));
    Ok((scene, world, lift))
}

/// Grid squares follow the original material coordinates through contact.
fn pattern() -> Result<TextureSet> {
    let (width, height) = (COLS * 32, ROWS * 32);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let border = x.min(width - 1 - x).min(y.min(height - 1 - y));
            let color = if border < 7 {
                [255, 157, 27]
            } else if (11..14).contains(&border) {
                [249, 216, 124]
            } else if (x + 1) % 32 < 2 || (y + 1) % 32 < 2 {
                [109, 208, 240]
            } else if (x / 32 + y / 32) % 2 == 0 {
                [15, 99, 172]
            } else {
                [21, 114, 186]
            };
            pixels.extend(color);
            pixels.push(255);
        }
    }
    Ok(TextureSet {
        base_color: Some(TextureMap::new(Texture::from_rgba8(width, height, pixels)?)),
        ..Default::default()
    })
}

fn main() -> Result<()> {
    let (mut scene, world, lift) = tooling()?;
    let mut solver = world.solver()?;
    let piston = scene.instances.len() - 1;
    let fabric = Material {
        roughness: 0.73,
        ..Material::plastic(Vec3::ONE)
    };
    scene.push(Instance::new(solver.mesh()?, fabric).with_textures(pattern()?));
    let camera = Camera {
        eye: vec3(1.02, 1.18, 1.57),
        target: vec3(0., 0.36, 0.),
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
        (600u16, 480u16)
    } else {
        (1200, 960)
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
        .unwrap_or(24)
        .min(FRAMES - 1);
    let range = if animation {
        0..FRAMES
    } else {
        index..index + 1
    };
    for i in range {
        let t = time(i);
        solver.seek(t)?;
        let pose = lift.sample(t);
        scene.instances[0].transform = pose.matrix();
        let height = 0.08 + pose.translation.y;
        scene.instances[piston].transform = Mat4::from_translation(Vec3::Y * (0.18 + height * 0.5))
            * Mat4::from_scale(vec3(1., height, 1.));
        scene.instances[piston + 1].mesh = solver.mesh()?.into();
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
    println!(
        "{} cloth vertices, final tick {:?}",
        solver.particles().len(),
        solver.contact_stats()
    );
    Ok(())
}

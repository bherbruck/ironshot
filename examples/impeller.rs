//! A free impeller sweeps through more than half a revolution inside
//! one physics tick. A probe enters the tip circle on the second pass.
//! Render 1 ms per video frame using `-- sweep.gif` or `-- sweep.png 40`.
use ironshot::{
    Camera, Exposure, Frame, Instance, Material, Rasterizer, Scene, Studio, geometry,
    glam::{Mat4, Vec3, vec3},
    rigid::{Body, CcdOptions, Shape, World},
};
use std::{
    error::Error,
    f32::consts::{FRAC_PI_2, TAU},
    sync::Arc,
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const FRAMES: u64 = 47;

fn assembly() -> Result<(Scene, World)> {
    let mut world = World::default();
    world.gravity = Vec3::ZERO;
    world.floor = None;
    world.ticks_per_second = 20;
    world.ccd = Some(CcdOptions::default());
    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.007, 0.014, 0.026);
    scene.lighting.studio = Some(Studio {
        intensity: 0.42,
        rotation: 0.44,
    });
    let graphite = Material::anodized(vec3(0.05, 0.08, 0.126));
    let steel = Material::brushed_aluminum();
    let copper = Material::anodized(vec3(0.96, 0.35, 0.035));
    let cyan = Material::plastic(vec3(0.015, 0.57, 0.77));
    let axial = Mat4::from_rotation_x(FRAC_PI_2);

    // A reference scale behind the plane of travel.
    for (r, d, z, material) in [
        (1.17, 0.076, -0.22, graphite),
        (1.16, 0.008, -0.17, steel),
        (1.145, 0.016, -0.162, graphite),
        (1.01, 0.007, -0.15, Material::rubber()),
    ] {
        scene.push(
            Instance::new(geometry::cylinder(r, d, 128)?, material)
                .with_transform(Mat4::from_translation(Vec3::Z * z) * axial),
        );
    }
    let tick = Arc::new(geometry::cuboid(vec3(0.014, 0.071, 0.008))?);
    for i in 0..120 {
        let scale = if i % 10 == 0 {
            Vec3::ONE
        } else {
            vec3(0.48, 0.52, 1.)
        };
        let pose = Mat4::from_rotation_z(i as f32 * TAU / 120.)
            * Mat4::from_translation(vec3(0., 1.077, -0.151))
            * Mat4::from_scale(scale);
        scene.push(
            Instance::new(tick.clone(), if i % 10 == 0 { copper } else { steel })
                .with_transform(pose),
        );
    }

    let blade = geometry::cuboid(vec3(2., 0.084, 0.142))?;
    let rotor = Body {
        shape: world.mesh_shape(&blade)?,
        angular_velocity: 100. * Vec3::Z,
        friction: 0.,
        ..Default::default()
    };
    scene.push(Instance::new(blade, steel));
    let id = world.attach(scene.instances.last().unwrap(), rotor)?;
    let mut attach = |part, material, matrix| -> Result<()> {
        scene.push(Instance::new(part, material).with_transform(matrix));
        world.bind(id, scene.instances.last().unwrap())?;
        Ok(())
    };
    for sign in [-1., 1.] {
        attach(
            geometry::cuboid(vec3(0.142, 0.085, 0.143))?,
            copper,
            Mat4::from_translation(sign * 0.929 * Vec3::X),
        )?;
        attach(
            geometry::cuboid(vec3(0.58, 0.025, 0.004))?,
            graphite,
            Mat4::from_translation(vec3(sign * 0.5, 0., 0.072)),
        )?;
    }
    for (r, h, z, m) in [
        (0.207, 0.17, 0., graphite),
        (0.183, 0.01, 0.09, copper),
        (0.163, 0.018, 0.101, steel),
        (0.071, 0.025, 0.121, graphite),
    ] {
        attach(
            geometry::cylinder(r, h, 64)?,
            m,
            Mat4::from_translation(Vec3::Z * z) * axial,
        )?;
    }
    for i in 0..6 {
        attach(
            geometry::cylinder(0.016, 0.015, 6)?,
            graphite,
            Mat4::from_rotation_z(TAU * i as f32 / 6.)
                * Mat4::from_translation(vec3(0.122, 0., 0.114))
                * axial,
        )?;
    }
    let axis = vec3(4f32.cos(), 4f32.sin(), 0.);
    let radius = 0.076;
    let probe = Body {
        shape: Shape::Sphere { radius },
        mass: 0.028,
        position: axis * 1.35,
        velocity: -axis * 12.,
        friction: 0.,
        restitution: 0.52,
        ..Default::default()
    };
    scene.push(
        Instance::new(geometry::sphere(radius, 48, 24)?, cyan).with_transform(probe.matrix()),
    );
    world.attach(scene.instances.last().unwrap(), probe)?;
    Ok((scene, world))
}

fn main() -> Result<()> {
    let (mut scene, world) = assembly()?;
    let mut solver = world.solver()?;
    let camera = Camera {
        eye: vec3(0.5, 1.20, 3.70),
        target: vec3(0., -0.045, 0.),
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
        .unwrap_or(40)
        .min(FRAMES - 1);
    let range = if animation {
        0..FRAMES
    } else {
        index..index + 1
    };

    let mut reported = false;
    for i in range {
        solver.seek(Duration::from_millis(i))?;
        if !reported && let Some(hit) = solver.impacts().first() {
            println!(
                "Contact at {:?}, impulse {:.4} N·s",
                hit.time, hit.normal_impulse
            );
            reported = true;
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

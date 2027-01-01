//! An off-center jet pushes a free vane through a smoke plume. Pressure
//! determines its motion after release. Run with `-- vane.png 0.54` or `-- vane.gif`.

use ironshot::{
    Camera, Exposure, Frame, Instance, Material, Rasterizer, Scene, Studio, geometry,
    geometry::sdf::Sdf,
    glam::{Mat4, Vec3, vec2, vec3},
    post::PostProcess,
    rigid::{Body, Shape, World},
    smoke::{GasBody, Plume, Source, Volume},
};
use std::{
    error::Error,
    f32::consts::{FRAC_PI_2, TAU},
    path::PathBuf,
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const JET_HEIGHT: f32 = 0.175;
const MASS: f32 = 0.055;

fn nozzle(scene: &mut Scene) -> Result<()> {
    let graphite = Material::anodized(vec3(0.055, 0.079, 0.116));
    let steel = Material::brushed_aluminum();
    let amber = Material::anodized(vec3(0.95, 0.29, 0.013));
    let mount =
        Mat4::from_translation(vec3(-0.55, JET_HEIGHT, 0.)) * Mat4::from_rotation_z(-FRAC_PI_2);
    let profile = [
        (0.104, -0.5),
        (0.18, -0.5),
        (0.18, -0.2),
        (0.122, -0.07),
        (0.122, -0.016),
        (0.115, 0.),
        (0.104, 0.),
        (0.104, -0.50),
    ]
    .map(|(r, y)| vec2(r, y));
    scene.push(
        Instance::new(geometry::lathe_profile(&profile, 64, 30.)?, steel).with_transform(mount),
    );
    for (r, length, h, material) in [
        (0.224, 0.054, -0.325, graphite),
        (0.228, 0.008, -0.345, amber),
        (0.188, 0.040, -0.240, graphite),
        (0.191, 0.009, -0.225, amber),
        (0.13, 0.031, -0.052, graphite),
        (0.131, 0.009, -0.037, amber),
    ] {
        let a = length * 0.5;
        let rim = [
            vec2(0.11, -a),
            vec2(r, -a),
            vec2(r, a),
            vec2(0.11, a),
            vec2(0.11, -a),
        ];
        scene.push(
            Instance::new(geometry::lathe_profile(&rim, 64, 30.)?, material)
                .with_transform(mount * Mat4::from_translation(Vec3::Y * h)),
        );
    }
    for i in 0..12 {
        let bolt = mount
            * Mat4::from_rotation_y(TAU * i as f32 / 12.)
            * Mat4::from_translation(vec3(0.203, -0.291, 0.));
        scene.push(Instance::new(geometry::cylinder(0.013, 0.024, 6)?, steel).with_transform(bolt));
    }
    Ok(())
}

fn vane(world: &mut World, scene: &mut Scene) -> Result<GasBody> {
    let half = vec3(0.047, 0.32, 0.19);
    let body = Body {
        position: vec3(0.02, 0., 0.),
        shape: Shape::Box { half },
        mass: MASS,
        release: Duration::from_millis(160),
        ..Default::default()
    };
    let steel = Material::brushed_aluminum();
    let enamel = Material::plastic(vec3(0.94, 0.18, 0.018));
    let graphite = Material::anodized(vec3(0.065, 0.090, 0.145));
    scene.push(Instance::new(geometry::cuboid(half * 2.)?, steel).with_transform(body.matrix()));
    let id = world.attach(scene.instances.last().unwrap(), body)?;
    let mut label = |part, material, local| -> Result<()> {
        scene.push(Instance::new(part, material).with_transform(body.matrix() * local));
        world.bind(id, scene.instances.last().unwrap())?;
        Ok(())
    };
    label(
        geometry::cuboid(vec3(0.005, 0.56, 0.31))?,
        graphite,
        Mat4::from_translation(Vec3::X * 0.048),
    )?;
    for sign in [-1., 1.] {
        label(
            geometry::cuboid(vec3(0.099, 0.065, 0.385))?,
            enamel,
            Mat4::from_translation(Vec3::Y * (sign * 0.29)),
        )?;
        for z in [-0.14, 0.14] {
            label(
                geometry::cylinder(0.014, 0.009, 6)?,
                steel,
                Mat4::from_translation(vec3(0.052, sign * 0.229, z))
                    * Mat4::from_rotation_z(FRAC_PI_2),
            )?;
        }
    }
    for k in -5..=5 {
        label(
            geometry::cuboid(vec3(0.006, 0.006, 0.213))?,
            steel,
            Mat4::from_translation(vec3(0.050, k as f32 * 0.034, 0.)),
        )?;
    }
    Ok(GasBody::new(
        id,
        Sdf::rounded_box(Vec3::ZERO, half, 0.)?,
        half.length(),
    ))
}

fn main() -> Result<()> {
    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.008, 0.014, 0.025);
    scene.lighting.studio = Some(Studio {
        intensity: 0.5,
        rotation: 0.8,
    });
    let mut world = World::default();
    world.floor = None;
    world.gravity = Vec3::ZERO;
    world.ticks_per_second = 50;
    nozzle(&mut scene)?;
    let links = [vane(&mut world, &mut scene)?];
    let plume = Plume {
        min: vec3(-0.9, -0.64, -0.44),
        cells: [92, 70, 44],
        cell_size: 0.02,
        ticks_per_second: world.ticks_per_second,
        pressure_iterations: 18,
        sources: vec![Source {
            center: vec3(-0.455, JET_HEIGHT, 0.),
            radius: 0.145,
            velocity: Vec3::X * 7.,
            density: 8.,
            turbulence: 1.15,
            heat: 0.05,
            duration: Some(Duration::from_millis(460)),
            ..Default::default()
        }],
        obstacles: vec![Sdf::cylinder(
            vec3(-1., JET_HEIGHT, 0.),
            vec3(-0.55, JET_HEIGHT, 0.),
            0.13,
        )?],
        buoyancy: 1.,
        vorticity: 8.3,
        ..Default::default()
    };
    let mut shot = plume.coupled(&world, &links, 1.2)?;
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    let animation = match path
        .as_deref()
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
    {
        Some("gif") => true,
        Some("png") => false,
        _ if path.is_none() => false,
        _ => return Err("supply a .png or .gif file".into()),
    };
    #[cfg(not(feature = "cli"))]
    if path.is_some() {
        return Err("enable the cli feature to export frames".into());
    }
    let camera = Camera {
        eye: vec3(0.83, 0.44, 1.62),
        target: vec3(-0.18, 0.06, 0.),
        ..Default::default()
    };
    let (w, h) = if animation {
        (640u16, 400u16)
    } else {
        (1120, 700)
    };
    let mut frame = Frame::new(w.into(), h.into())?;
    frame.enable_linear();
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
    let seconds = std::env::args()
        .nth(2)
        .as_deref()
        .unwrap_or("0.54")
        .parse::<f64>()?;
    let time = Duration::try_from_secs_f64(seconds)?;
    let frames = if animation { 21 } else { 1 };
    for i in 0..frames {
        let t = if animation {
            Duration::from_millis((i + 1) * 40)
        } else {
            time
        };
        shot.seek(t)?;
        shot.rigid().apply(&mut scene)?;
        let body = shot.rigid().bodies()[0];
        println!(
            "{:.2}s  position {:.4}, angular velocity {:.4}, pressure impulse {:.6} N·s",
            shot.gas().seconds(),
            body.position,
            body.angular_velocity,
            shot.impulses()[0].linear
        );
        exposure.render(
            &mut frame,
            &scene.lighting,
            [((), 1.)].into_iter(),
            |(), sample| renderer.render(&scene, &camera, sample),
        );
        shot.gas().composite(
            &mut frame,
            &camera,
            &scene.lighting,
            Volume {
                albedo: vec3(0.39, 0.74, 0.95),
                extinction: 7.8,
                emission: 0.,
                ..Default::default()
            },
        )?;
        PostProcess {
            vignette: 0.16,
            ..Default::default()
        }
        .apply(&mut frame, &scene.lighting, 0)?;
        #[cfg(feature = "cli")]
        if let Some(gif) = &mut gif {
            let mut image = gif::Frame::from_rgba_speed(w, h, &mut frame.rgba().to_owned(), 10);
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

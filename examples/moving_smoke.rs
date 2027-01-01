//! A rotating burner with three tangential fuel jets. The same rigid
//! motion drives the brass rotor, its voxelized silhouette and the flames.
//! cargo run --release --example moving_smoke -- rotor.png 1.15
//! Append `draft` for a half-resolution simulation and image.

use ironshot::{
    Camera, Exposure, Frame, Instance, Material, Rasterizer, Scene, Studio,
    geometry::{cylinder, lathe_profile, sdf::Sdf},
    glam::{Mat4, Quat, Vec3, vec2, vec3},
    post::PostProcess,
    smoke::{Kinematics, MovingBody, Plume, Source, Volume},
};
use std::{
    error::Error,
    f32::consts::{FRAC_PI_2, TAU},
    time::{Duration, Instant},
};

const ARM: f32 = 0.33;
fn pose(seconds: f64) -> Kinematics {
    Kinematics {
        rotation: Quat::from_rotation_z(0.62),
        angular_velocity: Vec3::Z * 2.15,
        ..Default::default()
    }
    .advance(seconds)
}

fn burner() -> Result<MovingBody, Box<dyn Error>> {
    let mut shape = Sdf::cylinder(-0.085 * Vec3::Z, 0.075 * Vec3::Z, 0.119)?;
    let mut sources = Vec::new();
    for k in 0..3 {
        let spin = Quat::from_rotation_z(TAU * k as f32 / 3.);
        shape = shape
            .union(Sdf::cylinder(
                spin * vec3(0.08, 0., 0.),
                spin * vec3(ARM, 0., 0.),
                0.035,
            )?)
            .union(Sdf::cylinder(
                spin * vec3(ARM, -0.083, 0.),
                spin * vec3(ARM, 0.063, 0.),
                0.054,
            )?);
        sources.push(Source {
            center: spin * vec3(ARM, -0.109, 0.),
            radius: 0.097,
            velocity: spin * vec3(0.4, -3.65, 0.06),
            density: 0.16,
            heat: 0.67,
            fuel: 1.25,
            premix: 0.56,
            turbulence: 1.05,
            seed: 53 * k,
            ..Default::default()
        });
    }
    let mut body = MovingBody::solid(shape, 0.41, pose);
    body.sources = sources;
    Ok(body)
}

// All dimensions are in the rotor's local space.
fn hardware(scene: &mut Scene, rotor: Mat4) -> Result<(), Box<dyn Error>> {
    let brass = Material {
        albedo: vec3(0.92, 0.47, 0.15),
        metallic: 0.89,
        roughness: 0.29,
        ..Default::default()
    };
    let steel = Material {
        albedo: vec3(0.31, 0.37, 0.44),
        metallic: 0.96,
        roughness: 0.31,
        ..Default::default()
    };
    let graphite = Material {
        albedo: vec3(0.035, 0.052, 0.071),
        roughness: 0.29,
        ..steel
    };
    let glow = Material {
        emission: vec3(4.5, 0.69, 0.16),
        ..brass
    };
    let mut turn = |transform, profile: &[(f32, f32)], material| -> Result<(), Box<dyn Error>> {
        let points = profile.iter().map(|&(r, y)| vec2(r, y)).collect::<Vec<_>>();
        let mesh = lathe_profile(&points, 72, 32.)?;
        scene.push(Instance::new(mesh, material).with_transform(transform));
        Ok(())
    };
    let hub = rotor * Mat4::from_rotation_x(FRAC_PI_2);
    turn(
        hub,
        &[
            (0., -0.084),
            (0.105, -0.084),
            (0.12, -0.069),
            (0.12, 0.044),
            (0.113, 0.052),
            (0., 0.052),
        ],
        graphite,
    )?;
    turn(
        hub,
        &[
            (0.119, -0.052),
            (0.127, -0.05),
            (0.127, -0.043),
            (0.119, -0.041),
        ],
        brass,
    )?;
    turn(
        hub,
        &[
            (0., 0.045),
            (0.113, 0.045),
            (0.113, 0.056),
            (0.104, 0.065),
            (0.063, 0.065),
            (0.056, 0.057),
            (0., 0.057),
        ],
        brass,
    )?;
    turn(
        hub,
        &[
            (0., 0.057),
            (0.049, 0.057),
            (0.045, 0.075),
            (0.036, 0.079),
            (0.032, 0.075),
            (0., 0.075),
        ],
        steel,
    )?;
    for k in 0..3 {
        let arm = rotor * Mat4::from_rotation_z(TAU * k as f32 / 3.);
        let shaft = arm * Mat4::from_rotation_z(-FRAC_PI_2);
        turn(
            shaft,
            &[
                (0.035, 0.105),
                (0.035, 0.16),
                (0.031, 0.167),
                (0.031, 0.26),
                (0.039, 0.269),
                (0.039, 0.307),
            ],
            steel,
        )?;
        for y in [0.123, 0.145, 0.256] {
            turn(
                shaft,
                &[
                    (0.031, y),
                    (0.041, y + 0.003),
                    (0.041, y + 0.011),
                    (0.031, y + 0.013),
                ],
                brass,
            )?;
        }
        let nozzle = arm * Mat4::from_translation(ARM * Vec3::X);
        turn(
            nozzle,
            &[
                (0.033, -0.083),
                (0.047, -0.083),
                (0.055, -0.077),
                (0.055, -0.058),
                (0.05, -0.052),
                (0.05, 0.041),
                (0.046, 0.053),
                (0.038, 0.061),
                (0., 0.061),
            ],
            brass,
        )?;
        turn(
            nozzle,
            &[
                (0.048, -0.047),
                (0.053, -0.042),
                (0.053, -0.031),
                (0.048, -0.027),
            ],
            graphite,
        )?;
        turn(
            nozzle,
            &[(0., -0.084), (0.037, -0.084), (0.037, -0.081)],
            glow,
        )?;
        turn(
            nozzle,
            &[
                (0.049, 0.028),
                (0.054, 0.032),
                (0.054, 0.04),
                (0.048, 0.044),
            ],
            steel,
        )?;
    }
    for k in 0..6 {
        let place = rotor
            * Mat4::from_rotation_z(TAU * k as f32 / 6.)
            * Mat4::from_translation(vec3(0.084, 0., 0.069))
            * Mat4::from_rotation_x(FRAC_PI_2);
        scene.push(Instance::new(cylinder(0.009, 0.012, 6)?, graphite).with_transform(place));
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let seconds = std::env::args()
        .nth(2)
        .as_deref()
        .unwrap_or("1.15")
        .parse::<f64>()?;
    let time = Duration::try_from_secs_f64(seconds)?;
    let draft = match std::env::args().nth(3).as_deref() {
        Some("draft") => true,
        None => false,
        _ => return Err("expected [image.png] [seconds] [draft]".into()),
    };
    let plume = Plume {
        min: vec3(-1.056, -0.93, -0.352),
        cells: if draft { [48, 52, 16] } else { [96, 104, 32] },
        cell_size: if draft { 0.044 } else { 0.022 },
        ticks_per_second: 60,
        pressure_iterations: if draft { 9 } else { 12 },
        sources: Vec::new(),
        vorticity: 8.5,
        buoyancy: 5.4,
        cooling: 3.3,
        dissipation: 1.1,
        ..Default::default()
    };
    let bodies = [burner()?];
    let mut solver = plume.solver_with_motion(&bodies)?;
    let start = Instant::now();
    solver.seek(time)?;
    println!(
        "simulation {:.2?} at {:.4} s, {:?}",
        start.elapsed(),
        solver.seconds(),
        solver.pressure_stats()
    );
    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.004, 0.008, 0.016);
    scene.lighting.studio = Some(Studio {
        intensity: 0.66,
        rotation: 0.82,
    });
    hardware(&mut scene, bodies[0].pose(solver.seconds()).matrix())?;
    scene.validate()?;
    let camera = Camera {
        eye: vec3(0.62, 0.37, 2.63),
        target: vec3(0., 0.095, 0.),
        ..Default::default()
    };
    let mut frame = if draft {
        Frame::new(380, 420)?
    } else {
        Frame::new(760, 840)?
    };
    frame.enable_linear();
    Exposure::new(&frame, 2)?.render(
        &mut frame,
        &scene.lighting,
        [((), 1.)].into_iter(),
        |(), target| Rasterizer::default().render(&scene, &camera, target),
    );
    solver.composite(
        &mut frame,
        &camera,
        &scene.lighting,
        Volume {
            albedo: vec3(0.23, 0.29, 0.37),
            extinction: 6.2,
            emission: 30.,
            ..Default::default()
        },
    )?;
    PostProcess {
        bloom: 0.085,
        vignette: 0.19,
        ..Default::default()
    }
    .apply(&mut frame, &scene.lighting, 0)?;
    #[cfg(feature = "import")]
    {
        let path = std::env::args_os()
            .nth(1)
            .unwrap_or_else(|| "rotor.png".into());
        image::save_buffer(
            path,
            frame.rgba(),
            frame.width(),
            frame.height(),
            image::ColorType::Rgba8,
        )?;
    }
    Ok(())
}

//! A fuel jet flows around a metal probe. The optional second argument
//! selects the shot time in seconds. The default feature set writes a PNG.
//!
//! cargo run --release --example plume -- plume.png 1.65

use std::{error::Error, time::Duration};

use ironshot::{
    Camera, Exposure, Frame, Instance, Material, Rasterizer, Scene, Studio,
    geometry::{
        lathe_profile,
        sdf::{Grid, Sdf},
    },
    glam::{Vec3, vec2, vec3},
    post::PostProcess,
    smoke::{Plume, Source, Volume},
};

fn main() -> Result<(), Box<dyn Error>> {
    let seconds = std::env::args()
        .nth(2)
        .as_deref()
        .unwrap_or("1.65")
        .parse::<f64>()?;
    let time = Duration::try_from_secs_f64(seconds)?;
    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.004, 0.009, 0.019);
    scene.lighting.studio = Some(Studio {
        intensity: 0.68,
        rotation: 0.5,
    });
    let brass = Material {
        albedo: vec3(0.84, 0.43, 0.14),
        roughness: 0.21,
        metallic: 0.85,
        ..Default::default()
    };
    let iron = Material {
        albedo: vec3(0.08, 0.12, 0.16),
        roughness: 0.36,
        metallic: 0.77,
        ..Default::default()
    };
    let ember = Material {
        emission: vec3(6.0, 0.9, 0.15),
        ..brass
    };
    let mut turn = |profile: &[(f32, f32)], material: Material| -> Result<(), Box<dyn Error>> {
        let profile: Vec<_> = profile.iter().map(|&(r, y)| vec2(r, y)).collect();
        let mesh = lathe_profile(&profile, 128, 26.0)?;
        scene.push(Instance::new(mesh, material));
        Ok(())
    };
    turn(
        &[
            (0.0, -0.37),
            (0.48, -0.37),
            (0.52, -0.33),
            (0.52, -0.313),
            (0.51, -0.307),
            (0.51, -0.297),
            (0.52, -0.291),
            (0.52, -0.27),
            (0.48, -0.23),
            (0.454, -0.23),
            (0.45, -0.236),
            (0.438, -0.236),
            (0.434, -0.23),
            (0.36, -0.23),
            (0.36, -0.18),
            (0.32, -0.14),
            (0.0, -0.14),
        ],
        iron,
    )?;
    turn(
        &[
            (0.0, -0.14),
            (0.295, -0.14),
            (0.295, -0.108),
            (0.285, -0.1),
            (0.22, -0.08),
            (0.19, 0.04),
            (0.22, 0.065),
            (0.22, 0.102),
            (0.212, 0.11),
            (0.145, 0.11),
            (0.145, 0.04),
            (0.0, 0.04),
        ],
        brass,
    )?;
    turn(
        &[(0.0, 0.04), (0.144, 0.04), (0.144, 0.09), (0.0, 0.09)],
        ember,
    )?;
    turn(
        &[(0.358, -0.21), (0.366, -0.21), (0.366, -0.2), (0.358, -0.2)],
        brass,
    )?;
    for y in [-0.058, -0.024, 0.01] {
        turn(
            &[(0.192, y), (0.25, y), (0.25, y + 0.013), (0.192, y + 0.013)],
            iron,
        )?;
    }

    // One shape defines both the visible probe and the impermeable air cells.
    // The spherical head splits the rising plume before it rejoins above.
    let head = vec3(0.07, 0.70, 0.0);
    let stem = Sdf::cylinder(head, head + Vec3::X * 1.35, 0.036)?;
    let probe = Sdf::sphere(head, 0.165)?.smooth_union(stem, 0.048)?;
    let grid = Grid::new(
        head - Vec3::splat(0.2),
        head + vec3(1.4, 0.2, 0.2),
        [144, 36, 36],
    );
    scene.push(Instance::new(
        probe.mesh(grid)?,
        Material {
            albedo: vec3(0.36, 0.41, 0.48),
            roughness: 0.24,
            metallic: 0.93,
            ..Material::default()
        },
    ));

    let plume = Plume {
        min: vec3(-0.8, 0.0, -0.8),
        cells: [60, 94, 60],
        cell_size: 1.6 / 60.0,
        vorticity: 14.0,
        obstacles: vec![probe],
        sources: vec![Source {
            center: Vec3::Y * 0.145,
            fuel: 1.0,
            premix: 0.5,
            density: 0.18,
            heat: 0.56,
            turbulence: 1.45,
            velocity: Vec3::Y * 2.0,
            ..Source::default()
        }],
        wind: Vec3::X * 0.16,
        ..Plume::default()
    };
    let mut solver = plume.solver()?;
    solver.seek(time)?;
    let camera = Camera {
        eye: vec3(1.25, 1.58, 3.3),
        target: vec3(0.06, 0.62, 0.),
        ..Camera::default()
    };
    let mut frame = Frame::new(540, 720)?;
    frame.enable_linear();
    Exposure::new(&frame, 2)?.render(
        &mut frame,
        &scene.lighting,
        std::iter::once(((), 1.0)),
        |(), target| Rasterizer::default().render(&scene, &camera, target),
    );
    solver.composite(
        &mut frame,
        &camera,
        &scene.lighting,
        Volume {
            albedo: vec3(0.26, 0.3, 0.38),
            emission: 21.0,
            extinction: 5.0,
            ..Volume::default()
        },
    )?;
    PostProcess {
        bloom: 0.11,
        vignette: 0.26,
        ..Default::default()
    }
    .apply(&mut frame, &scene.lighting, 0)?;
    #[cfg(feature = "cli")]
    {
        let path = std::env::args_os()
            .nth(1)
            .unwrap_or_else(|| "plume.png".into());
        let mut encoder =
            png::Encoder::new(std::fs::File::create(&path)?, frame.width(), frame.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut png = encoder.write_header()?;
        png.write_image_data(frame.rgba())?;
        png.finish()?;
        println!("Saved {}", std::path::Path::new(&path).display());
    }
    #[cfg(not(feature = "cli"))]
    println!(
        "Rendered {} pixels. Enable the cli feature to write PNG.",
        frame.ids().len()
    );
    Ok(())
}

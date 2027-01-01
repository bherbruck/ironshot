//! Shore break with a porous bank and two timed splash events.
//! cargo run --release --example water -- shore.png 0.32

use ironshot::{
    Camera, Exposure, Frame, Instance, Material, Projection, Rasterizer, Scene, Studio,
    glam::{Vec3, vec2, vec3},
    texture::{Texture, TextureMap, TextureSet, Wrap},
    water::{Impact, ShallowWater, WetFilm},
};
use std::{
    error::Error,
    time::{Duration, Instant},
};

fn main() -> Result<(), Box<dyn Error>> {
    let seconds = std::env::args()
        .nth(2)
        .as_deref()
        .unwrap_or("0.32")
        .parse::<f64>()?;
    let time = Duration::try_from_secs_f64(seconds)?;
    let [w, h] = [180u16, 196u16];
    let spacing = 0.008;
    let origin = vec2(w as f32, h as f32) * (-0.5 * spacing) - vec2(0., 0.12);
    let mut bed = Vec::new();
    for z in 0..h {
        for x in 0..w {
            let p = origin + spacing * (vec2(x as f32, z as f32) + 0.5);
            let edge =
                p.x + 0.185 - 0.24 * p.y + 0.028 * (23. * p.y).sin() + 0.011 * (49. * p.y).cos();
            let t = (0.5 + edge / 0.16).clamp(0., 1.);
            bed.push(0.067 - 0.066 * t * t * (3. - 2. * t));
        }
    }
    let spec = ShallowWater {
        cells: [w, h],
        origin,
        spacing,
        bed,
        level: 0.047,
        film: WetFilm {
            retention: 0.00035,
            capacity: 0.0007,
            absorption: 1.2,
            diffusivity: 0.00008,
            evaporation: 0.000015,
            ..Default::default()
        },
        impacts: vec![
            Impact {
                center: vec2(-0.245, -0.067),
                velocity: vec3(0.8, -3.7, 0.6),
                radius: 0.032,
                volume: 0.000023,
                droplets: 28,
                ..Default::default()
            },
            Impact {
                at: Duration::from_millis(183),
                center: vec2(0.013, 0.035),
                radius: 0.046,
                volume: 0.00027,
                velocity: Vec3::NEG_Y * 4.8,
                droplets: 67,
                seed: 37,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let start = Instant::now();
    let mut shot = spec.solver()?;
    shot.seek(time)?;
    println!(
        "{} ticks in {:.2?}, {} airborne drops, {:.3} litres remaining",
        shot.tick(),
        start.elapsed(),
        shot.drops().len(),
        shot.volume() * 1000.
    );

    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.012, 0.024, 0.033);
    scene.lighting.studio = Some(Studio {
        intensity: 0.92,
        rotation: 0.3,
    });
    // Reuse the same UV grid for the bank's colour and roughness, and the
    // water's foam tint. Alpha stays opaque on this single-sheet preview.
    let mut sand = Vec::new();
    let mut finish = Vec::new();
    let mut tint = Vec::new();
    for (i, &cell) in shot.cells().iter().enumerate() {
        let wet = shot.wetness(cell);
        let hash = (i as u32).wrapping_mul(2654435761);
        let grain = (hash ^ (hash >> 16)).wrapping_mul(2246822519) >> 24;
        let color =
            vec3(214., 168., 114.) * (0.91 + 0.09 * grain as f32 / 255.) * (1. - 0.48 * wet.sqrt());
        let rough = 0.9 - 0.69 * wet;
        let water = vec3(26., 122., 128.)
            .lerp(vec3(5., 55., 88.), (cell.depth / 0.045).clamp(0., 1.))
            .lerp(
                vec3(190., 235., 222.),
                (1.5 * cell.foam_fraction()).sqrt().min(1.) * (cell.depth / 0.016).clamp(0., 1.),
            );
        let rgba = |c: Vec3| [c.x as u8, c.y as u8, c.z as u8, 255];
        sand.extend(rgba(color));
        finish.extend([255, (255. * rough) as u8, 255, 255]);
        tint.extend(rgba(water));
    }
    let map = |bytes| -> Result<TextureMap, ironshot::texture::TextureError> {
        let texture = Texture::from_rgba8(w.into(), h.into(), bytes)?;
        Ok(TextureMap {
            wrap_u: Wrap::Clamp,
            wrap_v: Wrap::Clamp,
            ..TextureMap::new(texture)
        })
    };
    let bank = Material {
        albedo: Vec3::ONE,
        roughness: 1.,
        ..Default::default()
    };
    scene.push(
        Instance::new(shot.bed_mesh()?, bank).with_textures(TextureSet {
            base_color: Some(map(sand)?),
            metallic_roughness: Some(map(finish)?),
            ..Default::default()
        }),
    );
    let gloss = Material {
        albedo: Vec3::ONE,
        base_ior: 1.333,
        roughness: 0.095,
        clearcoat: 0.85,
        coat_roughness: 0.07,
        ..Default::default()
    };
    if let Some(mesh) = shot.surface_mesh(0.0006)? {
        scene.push(Instance::new(mesh, gloss).with_textures(TextureSet {
            base_color: Some(map(tint)?),
            ..Default::default()
        }));
    }
    if let Some(mesh) = shot.spray_mesh()? {
        scene.push(Instance::new(
            mesh,
            Material {
                albedo: vec3(0.045, 0.24, 0.34),
                metallic: 0.52,
                roughness: 0.105,
                ..gloss
            },
        ));
    }
    scene.validate()?;
    let camera = Camera {
        eye: vec3(0.03, 0.83, 0.65),
        target: vec3(-0.047, 0.134, 0.),
        projection: Projection::Perspective { fov_y: 0.55 },
        ..Default::default()
    };
    let mut frame = Frame::new(840, 600)?;
    Exposure::new(&frame, 2)?.render(
        &mut frame,
        &scene.lighting,
        [((), 1.)].into_iter(),
        |(), f| Rasterizer::default().render(&scene, &camera, f),
    );
    #[cfg(feature = "import")]
    {
        let path = std::env::args_os()
            .nth(1)
            .unwrap_or_else(|| "shore.png".into());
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

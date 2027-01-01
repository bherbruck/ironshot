//! Bake graduation marks onto a turned metal dial, then render it.
//! cargo run --release --no-default-features --example unwrap -- dial.ppm atlas.ppm

use ironshot::{
    Camera, Frame, Instance, Material, Projection, Rasterizer, Scene, Studio,
    geometry::{UnwrapOptions, lathe_profile, unwrap_uv},
    glam::{Vec3, vec2, vec3},
    texture::{TextureMap, TextureSet, Wrap},
};
use std::{
    error::Error,
    f32::consts::TAU,
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

fn ppm(path: &Path, w: u32, h: u32, pixels: &[u8]) -> io::Result<()> {
    let mut out = BufWriter::new(File::create_new(path)?);
    write!(out, "P6\n{w} {h}\n255\n")?;
    for p in pixels.as_chunks::<4>().0 {
        out.write_all(&p[..3])?;
    }
    out.flush()
}

// The markings depend only on object-space coordinates. Neighboring
// charts agree at the seams even when the packer rotates them.
fn finish(p: Vec3) -> [u8; 4] {
    let radius = p.x.hypot(p.z);
    let angle = p.x.atan2(-p.z).rem_euclid(TAU);
    let brass = [235, 175, 76, 255];
    let steel = [114, 137, 155, 255];
    if radius < 2.21 {
        return [43, 53, 63, 255];
    }
    if p.y < 1. {
        return if (angle * 64.).cos() > 0. {
            steel
        } else {
            [63, 81, 99, 255]
        };
    }
    if p.y < 1.499 || radius < 2.54 || (radius - 5.05).abs() < 0.055 {
        return brass;
    }
    let tick = 60. * angle / TAU;
    let index = tick.round() as u32 % 60;
    let offset = (tick - tick.round()).abs();
    if index == 0 && radius > 5.45 && offset < 0.38 * (radius - 5.45) {
        return [252, 90, 47, 255];
    }
    if index.is_multiple_of(5) && radius > 5.64 && offset < 0.19 {
        return brass;
    }
    if radius > 6.55 && offset < 0.09 {
        return [219, 241, 240, 255];
    }
    [21, 52, 72, 255]
}

fn main() -> Result<(), Box<dyn Error>> {
    let profile = [
        vec2(2.2, -2.),
        vec2(8., -2.),
        vec2(8., 1.),
        vec2(7.5, 1.5),
        vec2(2.2, 1.5),
        vec2(2.2, -2.),
    ];
    let source = lathe_profile(&profile, 128, 35.)?;
    let atlas = unwrap_uv(
        &source,
        UnwrapOptions {
            width: 1536,
            height: 1024,
            padding: 6,
            ..Default::default()
        },
    )?;
    let texture = atlas.bake_rgba8(|face, w| {
        let [a, b, c] = source.indices()[face].map(|i| source.positions()[i as usize]);
        finish(a * w.x + b * w.y + c * w.z)
    })?;
    println!(
        "{} islands, {:.1}% coverage, {:.3} maximum stretch",
        atlas.islands.len(),
        atlas.stats.coverage * 100.,
        atlas.stats.max_stretch
    );
    let mut map = TextureMap::new(texture.clone());
    map.wrap_u = Wrap::Clamp;
    map.wrap_v = Wrap::Clamp;
    let maps = TextureSet {
        base_color: Some(map),
        ..Default::default()
    };
    let material = Material {
        albedo: Vec3::ONE,
        metallic: 0.55,
        roughness: 0.32,
        ..Default::default()
    };
    let mut scene = Scene::default();
    scene.lighting.studio = Some(Studio::default());
    let dial = scene.push(Instance::new(atlas.mesh, material).with_textures(maps));
    scene.validate()?;
    let camera = Camera {
        eye: vec3(10., 21., 14.),
        projection: Projection::Orthographic { height: 19. },
        ..Default::default()
    };
    let mut frame = Frame::new(864, 736)?;
    Rasterizer::default().render(&scene, &camera, &mut frame);
    assert!(frame.ids().contains(&dial));
    let mut args = std::env::args_os().skip(1);
    if let Some(path) = args.next() {
        ppm(
            Path::new(&path),
            frame.width(),
            frame.height(),
            frame.rgba(),
        )?;
    }
    if let Some(path) = args.next() {
        ppm(
            Path::new(&path),
            texture.width(),
            texture.height(),
            texture.rgba(),
        )?;
    }
    Ok(())
}

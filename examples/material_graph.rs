//! Turned aluminum dial with a blue anodized insert and a brushed brass ring.
//!
//! cargo run --release --example material_graph -- dial.png

use ironshot::{
    Camera, Frame, Instance, Rasterizer, Scene, Studio, geometry,
    glam::{Vec2, vec2, vec3},
    nodes::{BakeOptions, Bump, MaterialGraph, Signal, Voronoi},
    texture::Wrap,
};
use std::error::Error;

fn finish() -> MaterialGraph {
    let center = Vec2::splat(0.5);
    let grain = Signal::noise([12, 12], 5, 42);
    let rings = Signal::rings(center, 92., grain.clone() * 0.12);
    let speckle = Signal::voronoi([74, 74], 15, Voronoi::Cell);
    let radius = Signal::radius(center);
    let blue = vec3(0.023, 0.12, 0.22);
    let gold = vec3(0.94, 0.5, 0.14);
    let satin = vec3(0.62, 0.69, 0.76);
    let navy = vec3(0.012, 0.026, 0.048);
    let zones = radius.ramp([
        (0.0, satin),
        (0.147, satin),
        (0.15, navy),
        (0.16, navy),
        (0.163, blue),
        (0.367, blue),
        (0.369, gold),
        (0.381, gold),
        (0.383, navy),
        (0.403, navy),
        (0.405, satin),
        (0.469, satin),
        (0.471, navy),
    ]);
    // One shared cutting pattern modulates the finish and the surface relief.
    let cut = rings * 0.83 + grain * 0.12 + speckle * 0.05;
    let exterior = radius.smoothstep(0.46, 0.49);
    MaterialGraph {
        base_color: Some(zones * cut.mix(0.75, 1.0)),
        roughness: Some(cut.mix(0.24, 0.46)),
        metallic: Some(exterior.mix(0.79, 0.35)),
        normal: Some(Bump {
            height: cut,
            strength: -0.00047,
        }),
        ..Default::default()
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let graph = finish();
    let maps = graph.bake_with(BakeOptions {
        width: 1024,
        height: 1024,
        samples_per_axis: 2,
        wrap: Wrap::Clamp,
    })?;
    let dial = geometry::lathe_profile(
        &[
            vec2(0.105, -0.12),
            vec2(0.96, -0.12),
            vec2(1.0, -0.08),
            vec2(1.0, 0.07),
            vec2(0.94, 0.13),
            vec2(0.81, 0.13),
            vec2(0.8, 0.104),
            vec2(0.33, 0.104),
            vec2(0.3, 0.15),
            vec2(0.125, 0.15),
            vec2(0.105, 0.13),
            vec2(0.105, -0.12),
        ],
        192,
        28.,
    )?;
    let uv = dial
        .positions()
        .iter()
        .map(|p| vec2(p.x, p.z) * 0.5 + Vec2::splat(0.5))
        .collect();
    let mut scene = Scene::default();
    scene.lighting.studio = Some(Studio {
        intensity: 0.45,
        rotation: 0.6,
    });
    scene.lighting.ambient *= 0.45;
    scene.push(Instance::new(dial.with_uvs(uv)?, graph.neutral_factors()).with_textures(maps));
    scene.validate()?;

    #[cfg(feature = "import")]
    if let Some(path) = std::env::args_os().nth(1)
        && std::path::Path::new(&path)
            .extension()
            .is_some_and(|e| e == "glb")
    {
        std::fs::write(path, ironshot::export::glb(&scene)?)?;
        return Ok(());
    }
    let mut frame = Frame::new(960, 720)?;
    let camera = Camera {
        eye: vec3(1.39, 2.16, 1.47),
        target: vec3(0., -0.14, 0.),
        ..Default::default()
    };
    Rasterizer::default().render(&scene, &camera, &mut frame);
    #[cfg(feature = "cli")]
    if let Some(path) = std::env::args_os().nth(1) {
        let mut png =
            png::Encoder::new(std::fs::File::create(&path)?, frame.width(), frame.height());
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        let mut writer = png.write_header()?;
        writer.write_image_data(frame.rgba())?;
        writer.finish()?;
        println!("Saved {}", std::path::Path::new(&path).display());
    }
    println!(
        "{} visible dial pixels",
        frame.ids().iter().filter(|&&id| id != 0).count()
    );
    Ok(())
}

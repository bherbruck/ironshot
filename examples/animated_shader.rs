//! Woven copper and teal. A signed float field displaces an animated cloth.
//! A separate shader drives its woven finish and traveling embroidered lines.
//!
//! cargo run --release --example animated_shader -- silk.gif
//! cargo run --release --example animated_shader -- silk.png

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Mesh, Projection, Rasterizer, Scene,
    animation::{Channel, Ease, Keyframe},
    glam::{Vec2, Vec3, vec2, vec3},
    nodes::{
        BakeOptions, Bump, Color, FloatTexture, Inputs, MaterialGraph, Output, Scalar, Uv, Weave,
    },
    post::PostProcess,
    texture::Wrap,
};
use std::{error::Error, f32::consts::TAU, time::Duration};

const PERIOD: Duration = Duration::from_millis(2400);
type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn folds() -> MaterialGraph {
    let uv = Uv::mesh();
    let phase = Scalar::phase(PERIOD) * TAU;
    let s = uv.u() * TAU;
    let t = uv.v() * TAU;
    let crest =
        s.clone() * 2.85 + t.clone() * 1.25 + (t.clone() * 1.7 - phase.clone()).sin() * 0.93;
    let z = crest.sin() * 0.27
        + (s * 1.62 - t * 1.53 + phase).sin() * 0.124
        + (crest * 2.).cos() * 0.04;
    // This output is sampled as RGB32F. Valleys remain below zero.
    MaterialGraph {
        base_color: Some(z.into()),
        ..Default::default()
    }
}

fn textile() -> Result<MaterialGraph> {
    let phase = Scalar::phase(PERIOD);
    let t = phase.clone() * TAU;
    let uv = Uv::mesh();
    let cloth = uv.weave([96, 60], Weave::Twill, 0.91);
    let base = Color::parameter("warp", vec3(0.013, 0.32, 0.31));
    let thread = Color::from(vec3(0.003, 0.026, 0.049)).lerp(base, &cloth.warp);

    // A slowly orbiting warp field bends the printed wavefronts.
    let sample = uv.clone() + Uv::combine(t.cos(), t.sin()).scale(0.09);
    let warp = sample.noise([4, 3], 3, 12);
    let center = (uv.clone() - Vec2::splat(0.5)) * vec2(1.6, 1.);
    let field = center.length() * 7. + warp * 1.6 + uv.v() * 2.3 - phase;
    let edge = (field.fract() - 0.5).abs();
    let ink = edge.smoothstep(0.055, 0.079);
    let narrow = (edge - 0.132).abs().smoothstep(0.009, 0.021);
    let mask = Scalar::from(1.) - ink * narrow;
    let copper = Color::from(vec3(0.93, 0.34, 0.056));
    let silk = thread.lerp(&copper, &mask).scale(cloth.occlusion);
    let glint = Scalar::driven(Channel::new([
        Keyframe::new(Duration::ZERO, 0.04).with_ease(Ease::Smooth),
        Keyframe::new(PERIOD / 2, 0.62).with_ease(Ease::Smooth),
        Keyframe::new(PERIOD, 0.04).with_ease(Ease::Smooth),
    ])?);
    Ok(MaterialGraph {
        base_color: Some(silk.into()),
        roughness: Some(Scalar::from(0.56).lerp(0.29, &mask).into()),
        metallic: Some((mask.clone() * 0.78 + 0.12).into()),
        emission: Some(copper.scale(mask * glint).into()),
        normal: Some(Bump {
            height: cloth.height.into(),
            strength: 0.0023,
        }),
        ..Default::default()
    })
}

fn cloth(height: &FloatTexture) -> Result<Mesh> {
    let (w, h) = (height.width(), height.height());
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uv = Vec::new();
    let mut faces = Vec::new();
    let size = vec2(5.6, 3.5);
    let step = vec2(1. / w as f32, 1. / h as f32);
    let z = |p| height.sample(p).x;
    for y in 0..h {
        for x in 0..w {
            let p = vec2(x as f32 + 0.5, y as f32 + 0.5) * step;
            let point = (p - Vec2::splat(0.5)) * size;
            positions.push(vec3(point.x, -point.y, z(p)));
            let dx = z(p + Vec2::X * step) - z(p - Vec2::X * step);
            let dy = z(p + Vec2::Y * step) - z(p - Vec2::Y * step);
            normals.push(vec3(
                -dx / (2. * step.x * size.x),
                dy / (2. * step.y * size.y),
                1.,
            ));
            uv.push(p);
            let i = x + y * w;
            if x > 0 && y > 0 {
                faces.extend([[i - w - 1, i - 1, i], [i - w - 1, i, i - w]]);
            }
        }
    }
    Ok(Mesh::new(positions, faces)?
        .with_normals(normals)?
        .with_uvs(uv)?)
}

fn main() -> Result<()> {
    let form = folds();
    let finish = textile()?;
    let surface = form.compile()?;
    let shader = finish.compile()?;
    let mut inputs = Inputs::default();
    inputs.set_color("warp", vec3(0.008, 0.27, 0.34));
    let camera = Camera {
        eye: vec3(0.45, 0.68, 5.),
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 2.95 },
        ..Default::default()
    };
    let mut scene = Scene::default();
    scene.lighting.ambient = vec3(0.14, 0.21, 0.27);
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(-0.76, 1., 0.48), vec3(3.5, 3.1, 2.78)),
        DirectionalLight::new(vec3(0.8, 0.4, 0.1), vec3(0.3, 1.8, 2.8)),
        DirectionalLight::new(vec3(0.2, -1., 0.43), vec3(1.4, 0.85, 0.66)),
    ];
    let grade = PostProcess {
        vignette: 0.25,
        grain: 0.007,
        ..Default::default()
    };
    let mut raster = Rasterizer::default();
    let mut render = |frame: &mut Frame, time| -> Result<()> {
        inputs.time = time;
        let grid = surface.bind(&inputs)?.bake_linear(
            Output::BaseColor,
            BakeOptions {
                width: 176,
                height: 110,
                wrap: Wrap::Clamp,
                ..Default::default()
            },
        )?;
        let maps = shader.bind(&inputs)?.bake(BakeOptions {
            width: frame.width(),
            height: frame.height(),
            samples_per_axis: 2,
            wrap: Wrap::Clamp,
        })?;
        let cloth = Instance::new(cloth(&grid)?, finish.neutral_factors()).with_textures(maps);
        if let Some(instance) = scene.instances.first_mut() {
            instance.mesh = cloth.mesh;
            instance.textures = cloth.textures;
        } else {
            scene.push(cloth);
        }
        frame.enable_linear();
        raster.render(&scene, &camera, frame);
        grade.apply(frame, &scene.lighting, 31)?;
        Ok(())
    };
    #[cfg(feature = "cli")]
    let file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    #[cfg(feature = "cli")]
    if let Some(path) = &file
        && path.extension().is_some_and(|x| x == "gif")
    {
        let mut gif = gif::Encoder::new(std::fs::File::create(path)?, 512, 320, &[])?;
        gif.set_repeat(gif::Repeat::Infinite)?;
        let mut frame = Frame::new(512, 320)?;
        for i in 0..48 {
            render(&mut frame, PERIOD * i / 48)?;
            let mut image = gif::Frame::from_rgba_speed(512, 320, &mut frame.rgba().to_owned(), 12);
            image.delay = 5;
            gif.write_frame(&image)?;
        }
        return Ok(());
    }
    let mut frame = Frame::new(1280, 800)?;
    render(&mut frame, PERIOD / 3)?;
    #[cfg(feature = "cli")]
    if let Some(path) = file {
        let mut encoder =
            png::Encoder::new(std::fs::File::create(path)?, frame.width(), frame.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(frame.rgba())?;
        writer.finish()?;
    }
    println!(
        "Rendered {} by {} woven textile",
        frame.width(),
        frame.height()
    );
    Ok(())
}

//! Seek to a frame of a three-second title sequence and write a PNG.
//!
//!     cargo run --example titles -- path/to/bold.ttf bearing.png 35
//!     cargo run --example titles -- latin.ttf sample.png 35 "Axial load  /  الحمل المحوري" arabic.ttf
//!
//! Optional arguments are the frame (0 through 71 at 24 fps), caption and
//! fallback font. Supply the caption in logical Unicode order. For a sequence,
//! build the layers once and repeat the render and composite calls.

use std::{env, error::Error, fs, io::BufWriter};

use ironshot::{
    Exposure, Frame, Rasterizer,
    animation::{Channel, Ease, FrameRate, Keyframe},
    compositor::{
        Font, Layer, LineCap, Matte, PathBuilder, Rect, Stroke, Text, TextSettings, composite,
    },
    demo,
    glam::{Affine2, Vec3, vec2, vec3},
};

fn lettering(
    font: &Font,
    fps: FrameRate,
    caption: &str,
    fallbacks: &[&Font],
) -> Result<Vec<Layer>, Box<dyn Error>> {
    let orange = vec3(3.6, 0.29, 0.012);
    let paper = vec3(4., 4., 3.9);
    let mut layers = Vec::new();

    // A moving matte reveals each line independently in its own coordinate space.
    for (label, size, y, color, delay, tracking) in [
        ("01   /   ASSEMBLY", 18., 183., orange, 0, 1.5),
        ("Thrust", 92., 238., paper, 3, 0.),
        ("bearing", 92., 332., paper, 6, 0.),
        (caption, 25., 494., Vec3::splat(0.75), 11, 0.),
    ] {
        let settings = TextSettings {
            fallbacks,
            tracking,
            ..Default::default()
        };
        let text = Text::layout(font, label, size, &settings)?;
        let bounds = text.size();
        let start = if text.is_rtl() { bounds.x } else { -bounds.x };
        let mut layer = Layer::new(text, color);
        let scale = (405. / bounds.x).min(120. / bounds.y).min(1.);
        layer.placement.base =
            Affine2::from_translation(vec2(84., y)) * Affine2::from_scale(vec2(scale, scale));
        let mut reveal = Matte::new(PathBuilder::from_rect(
            Rect::from_xywh(0., 0., bounds.x, bounds.y).unwrap(),
        ));
        reveal.placement.translation = Some(Channel::new([
            Keyframe::new(fps.time(delay), vec2(start, 0.)).with_ease(Ease::Smooth),
            Keyframe::new(fps.time(delay + 15), vec2(0., 0.)).with_ease(Ease::Smooth),
        ])?);
        layer.matte = Some(reveal);
        layers.push(layer);
    }

    let mut line = PathBuilder::new();
    line.move_to(0., 0.);
    line.line_to(365., 0.);
    let mut rule = Layer::stroke(
        &line.finish().unwrap(),
        &Stroke {
            width: 2.,
            line_cap: LineCap::Round,
            ..Default::default()
        },
        orange,
    )?;
    rule.placement.base = Affine2::from_translation(vec2(84., 461.));
    rule.placement.scale = Some(Channel::new([
        Keyframe::new(fps.time(6), vec2(0., 1.)).with_ease(Ease::Smooth),
        Keyframe::new(fps.time(23), vec2(1., 1.)).with_ease(Ease::Smooth),
    ])?);
    layers.push(rule);
    for layer in &mut layers {
        layer.fade = Some(Channel::new([
            Keyframe::new(fps.time(58), 1.).with_ease(Ease::Smooth),
            Keyframe::new(fps.time(71), 0.).with_ease(Ease::Smooth),
        ])?);
    }
    Ok(layers)
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let bytes = fs::read(args.next().ok_or("supply a TrueType font path")?)?;
    let output = args.next().ok_or("supply an output PNG path")?;
    let index = args
        .next()
        .map(|v| v.to_string_lossy().parse::<u64>())
        .transpose()?
        .unwrap_or(35);
    if index >= 72 {
        return Err("frame must be in 0..72".into());
    }
    let fps = FrameRate::new(24, 1)?;
    let font = Font::from_bytes(bytes, Default::default())?;
    let caption = args
        .next()
        .unwrap_or_else(|| "Axial load distribution".into());
    let fallback = args
        .next()
        .map(fs::read)
        .transpose()?
        .map(|data| Font::from_bytes(data, Default::default()))
        .transpose()?;
    let fallbacks = fallback.iter().collect::<Vec<_>>();
    let layers = lettering(&font, fps, &caption.to_string_lossy(), &fallbacks)?;
    let mut frame = Frame::new(1280, 720)?;
    frame.enable_linear();
    let mut scene = demo::scene()?;
    let camera = demo::camera(frame.aspect()).dolly(1.38);
    let camera = camera
        .pin_subject(camera.target, frame.aspect(), vec2(0.671, 0.51))
        .ok_or("invalid camera")?;
    demo::animate(&mut scene, index as f32 / 72. + 0.5);
    let mut renderer = Rasterizer::default();
    let mut exposure = Exposure::new(&frame, 2)?;
    exposure.render(
        &mut frame,
        &scene.lighting,
        std::iter::once(((), 1.)),
        |(), sample| renderer.render(&scene, &camera, sample),
    );
    composite(&mut frame, &scene.lighting, &layers, fps.time(index))?;

    let mut png = png::Encoder::new(
        BufWriter::new(fs::File::create(output)?),
        frame.width(),
        frame.height(),
    );
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header()?.write_image_data(frame.rgba())?;
    Ok(())
}

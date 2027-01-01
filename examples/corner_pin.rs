//! Pin a transparent overlay onto the next frame of a shot.
//!
//! cargo run --example corner_pin -- first.jpg next.jpg badge.png out.png 80 40 400 45 390 190 90 200
//!
//! The eight numbers are the reference plane's TL, TR, BR, BL coordinates
//! in pixels. Omit all arguments to run a generated map example.

use ironshot::{
    Frame, Lighting, ToneMap,
    glam::{Vec2, vec2},
    tracking::{PlanarTracker, Quad, corner_pin},
};
use std::error::Error;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> Result<()> {
    let view = Lighting {
        tone_map: ToneMap::Clip,
        ..Default::default()
    };
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (first,mut next,overlay,plane,path)=match args.as_slice(){
        []|[_]=>{
            let (first,next,overlay,plane)=demo(&view)?;
            (first,next,overlay,plane,args.first().map_or("tracked.png",String::as_str))
        }
        #[cfg(feature="import")]
        [a,b,layer,output,coords @ ..] if coords.len()==8 =>{
            let mut plane=[Vec2::ZERO;4];
            for (point,pair) in plane.iter_mut().zip(coords.as_chunks::<2>().0){
                *point=vec2(pair[0].parse()?,pair[1].parse()?);
            }
            (load(a)?,load(b)?,load(layer)?,plane,output.as_str())
        }
        _=>return Err("expected an output name, or (with import) first next overlay output x1 y1 x2 y2 x3 y3 x4 y4".into()),
    };
    let track = PlanarTracker::default().track(&first, &next, plane)?;
    let pin = track.motion.map_quad(plane)?;
    corner_pin(&mut next, &overlay, pin, 1., &view)?;
    println!("{} inliers, {:.3} px RMS", track.inliers.len(), track.rms);
    #[cfg(feature = "import")]
    image::save_buffer(
        path,
        next.rgba(),
        next.width(),
        next.height(),
        image::ColorType::Rgba8,
    )?;
    #[cfg(not(feature = "import"))]
    println!("Enable import to save {path}");
    Ok(())
}

#[cfg(feature = "import")]
fn load(path: &str) -> Result<Frame> {
    let image = image::open(path)?.into_rgba8();
    let mut frame = Frame::new(image.width(), image.height())?;
    frame.replace_rgba(&image)?;
    Ok(frame)
}

fn paint(mut f: impl FnMut(Vec2) -> [u8; 4]) -> Result<Frame> {
    let mut frame = Frame::new(512, 320)?;
    for (i, color) in frame
        .planes_mut()
        .rgba
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
    {
        *color = f(vec2((i % 512) as f32, (i / 512) as f32));
    }
    Ok(frame)
}

fn demo(view: &Lighting) -> Result<(Frame, Frame, Frame, Quad)> {
    let paper = [243, 240, 222, 255];
    let mut first = paint(|_| paper)?;
    // Irregular, deterministic street blocks provide local texture.
    let mut seed = 43u32;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as usize % n
    };
    let mut y = 8;
    let pixels = first.planes_mut().rgba.as_chunks_mut::<4>().0;
    while y < 300 {
        let h = 10 + random(19);
        let mut x = 8;
        while x < 490 {
            let w = 9 + random(26);
            let color = match random(9) {
                0 => [85, 144, 105, 255],
                1 => [210, 156, 111, 255],
                2 => [91, 116, 126, 255],
                _ => [174, 182, 179, 255],
            };
            for row in y..(y + h).min(312) {
                pixels[row * 512 + x..row * 512 + (x + w).min(504)].fill(color);
            }
            x += w + 3 + random(5);
        }
        y += h + 5;
    }
    for (i, color) in pixels.iter_mut().enumerate() {
        let x = (i % 512) as f32;
        let y = (i / 512) as f32;
        let distance = (x - 170. - 0.33 * y - 40. * (y / 53.).sin()).abs();
        if distance < 22. {
            *color = if distance < 17. {
                [54, 153, 189, 255]
            } else {
                paper
            };
        }
    }
    let plane = [Vec2::ZERO, vec2(512., 0.), vec2(512., 320.), vec2(0., 320.)];
    let target = [
        vec2(17., 24.),
        vec2(493., 4.),
        vec2(521., 300.),
        vec2(-8., 324.),
    ];
    let mut next = paint(|_| [24, 34, 48, 255])?;
    corner_pin(&mut next, &first, target, 1., view)?;
    let overlay = paint(|p| {
        let delta = p - vec2(315., 144.);
        let r = delta.length();
        let ring = (p.distance(vec2(315., 196.)) - 30.).abs();
        if r < 10. {
            [255, 255, 255, 255]
        } else if r < 25. || (delta.y >= 0. && delta.y + delta.x.abs() * 2. < 52.) {
            [235, 49, 37, 255]
        } else if ring <= 2. {
            [241, 48, 28, 220]
        } else if ring < 4. || r < 28. {
            [255, 255, 255, 230]
        } else {
            [0; 4]
        }
    })?;
    Ok((first, next, overlay, plane))
}

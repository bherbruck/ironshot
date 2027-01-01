//! A flexible woven label, lit folds and a metal clip swinging in front.
//! cargo run --release --example surface_tracks -- swatch
//! With default features this writes swatch.png and swatch.gif.
use ironshot::{
    Frame, Lighting, ToneMap,
    glam::{Vec2, Vec3, vec2, vec3},
    tracking::SurfaceTracker,
};
use rayon::prelude::*;
use std::f32::consts::TAU;

const WIDTH: usize = 672;
const HEIGHT: usize = 416;
const LO: Vec2 = Vec2::new(96., 64.);
const HI: Vec2 = Vec2::new(576., 352.);
const FRAMES: usize = 48;

fn grain(p: Vec2) -> f32 {
    let i = p.floor().as_ivec2();
    let f = p - p.floor();
    let hash = |x: i32, y: i32| {
        let v = (x as u32).wrapping_mul(0x9e3779b9) ^ (y as u32).wrapping_mul(0x85ebca6b);
        let v = (v ^ (v >> 16)).wrapping_mul(0x7feb352d);
        let v = (v ^ (v >> 15)).wrapping_mul(0x846ca68b);
        (v ^ (v >> 16)) as f32 / u32::MAX as f32 - 0.5
    };
    let row = |y| hash(i.x, y) * (1. - f.x) + hash(i.x + 1, y) * f.x;
    row(i.y) * (1. - f.y) + row(i.y + 1) * f.y
}

fn byte(rgb: Vec3) -> [u8; 3] {
    rgb.to_array().map(|v| v.round() as u8)
}

fn cotton(p: Vec2) -> f32 {
    let weave = ((p.x - p.y) * 2.6).sin() * 0.054 + ((p.x + p.y) * 1.85).sin() * 0.043;
    1. + weave + grain(p) * 0.13 + grain(p / 3.4) * 0.46 + grain(p / 7.2) * 0.17
}

// Ground truth is used only to generate the input and measure attachment.
fn warp(p: Vec2, t: f32) -> Vec2 {
    let a = 0.013 * p.x + 0.0038 * p.y;
    p + vec2(
        14. * t.sin() + 10. * (p.y * 0.013 + t).cos() * t.sin(),
        14. * ((a + t).sin() - a.sin()) + 6. * t.sin(),
    )
}

fn light(p: Vec2, t: f32) -> f32 {
    let a = p.x * 0.018 + p.y * 0.007 + t;
    let ridge = (-((a.sin() + 0.25) * 3.).powi(2)).exp();
    let rim = ((p.x + 0.15 * p.y) * 0.043 + 0.7 * t.sin()).cos();
    let v = (p - vec2(320., 155.)) / vec2(425., 370.);
    (0.92 + 0.24 * a.cos() + 0.21 * ridge + 0.073 * rim - 0.48 * v.length_squared()).max(0.24)
}

fn stitches(p: Vec2) -> f32 {
    let dx = (p.x.rem_euclid(9.) - 4.5).abs();
    (1.2 - vec2((dx - 2.6).max(0.), p.y).length()).clamp(0., 1.)
}

fn fabric(p: Vec2) -> Vec3 {
    let mut color = vec3(24., 83., 91.);
    let edge = p.x + 0.05 * p.y - 74.;
    if edge < 12. {
        color *= 0.78;
        if edge < 6. {
            color = vec3(17., 40., 45.);
            if edge < 1. {
                color = vec3(223., 82., 35.) * (0.96 + 0.10 * (p.y * 1.83).sin());
                if edge < -42. {
                    color = vec3(14., 31., 35.);
                }
                let stitch = stitches(vec2(p.y, (edge + 20.).abs() - 14.));
                color = color.lerp(vec3(255., 182., 99.), stitch * 0.88);
            }
        }
    }
    let seam = (p.y - 208.).abs() - 154.;
    if seam.abs() < 12. {
        color *= 1. - 0.48 * (-seam.powi(2) * 0.32).exp() + 0.18 * (-(seam - 2.).powi(2)).exp();
        color = color.lerp(
            vec3(133., 171., 159.),
            0.76 * stitches(vec2(p.x, seam.abs() - 6.)),
        );
    }
    color * cotton(p)
}

// Rounded tubular carabiner with a cool reflection and a knurled brass gate.
// Return the animated foreground and its independently supplied holdout matte.
fn foreground(p: Vec2, t: f32, rgb: Vec3) -> (Vec3, u8) {
    let angle = -0.54 + 0.18 * t.sin();
    let center = vec2(580. - 119. * t.sin(), 376. + 92. * t.cos());
    let q = (p - center).rotate(Vec2::from_angle(angle));
    let curve = vec2(q.x, q.y - q.y.clamp(-86., 86.));
    let u = curve.length() - 57.;
    let gate = q.x < 0. && q.y.abs() < 52.;
    let tube = if gate { 17. } else { 11. };
    let distance = u.abs() - tube;
    let coverage = (0.5 - distance).clamp(0., 1.);
    let shadow = ((q - vec2(11., 15.))
        .x
        .hypot(q.y - 15. - (q.y - 15.).clamp(-86., 86.))
        - 57.)
        .abs();
    let backdrop = rgb * (1. - 0.62 * (-(shadow / 28.).powi(2)).exp());
    if coverage <= 0. {
        return (backdrop, 255);
    }
    let a = u / tube;
    let b = curve.normalize_or_zero().dot(vec2(-0.8, -0.6));
    let l = 0.48
        + 0.25 * b * a
        + 0.34 * (a * 6. + 0.9 * b).cos()
        + 0.68 * (-((a + 0.32 * b - 0.43) * 9.).powi(2)).exp();
    let metal = if gate {
        let ridge = if q.y.abs() < 42. {
            0.92 + 0.22 * (q.y * 2.37).cos()
        } else {
            0.65
        };
        vec3(255., 151., 57.) * ridge
    } else {
        vec3(185., 204., 208.)
    };
    (
        backdrop.lerp(metal * (l + 0.09 * grain(p)), coverage),
        ((1. - coverage) * 255.) as u8,
    )
}

fn plate(t: f32) -> (Frame, Vec<u8>) {
    let mut pixels = vec![[0; 4]; WIDTH * HEIGHT];
    let mut mask = vec![0; WIDTH * HEIGHT];
    pixels
        .par_iter_mut()
        .zip(&mut mask)
        .enumerate()
        .for_each(|(i, (pixel, alpha))| {
            let p = vec2((i % WIDTH) as f32, (i / WIDTH) as f32) + 0.5;
            let mut q = p;
            for _ in 0..6 {
                q += p - warp(q, t);
            }
            let (rgb, v) = foreground(p, t, fabric(q) * light(q, t));
            let [r, g, b] = byte(rgb);
            *pixel = [r, g, b, 255];
            *alpha = v;
        });
    let mut frame = Frame::new(WIDTH as u32, HEIGHT as u32).unwrap();
    frame.replace_rgba(pixels.as_flattened()).unwrap();
    (frame, mask)
}

// An original mountain insignia. These shapes are evaluated in rest UVs,
// never at screen positions from the synthetic deformation.
fn print(p: Vec2) -> Vec3 {
    let cream = vec3(248., 233., 200.);
    let sun = vec3(252., 100., 47.);
    let hill = vec2(p.x, p.y + 26.);
    let ridge = (hill.x + 15.).abs() * 1.31 - 76.;
    let front = (hill.x - 31.).abs() * 1.16 - 47.;
    if hill.y < 0. && hill.y > ridge.min(front) {
        if (hill.y - ridge < 15. && hill.y < front - 6.) || (0. ..14.).contains(&(hill.y - front)) {
            return cream;
        }
    } else if (hill - vec2(29., -54.)).length() < 31. && hill.y < ridge.min(front) - 6. {
        return sun;
    }
    let q = vec2(p.x + 147., p.y - 1.);
    if (0. ..66.).contains(&q.y) {
        let a = (q.x - 34.).abs() - 0.39 * q.y;
        let l = q.x - 79.;
        let t = q.x - 145.;
        let o = (q - vec2(256., 33.)).length();
        if ((-8.0..9.).contains(&a) || q.y > 37. && q.y < 51. && a < 9.) && q.x >= 0.
            || (0. ..55.).contains(&l) && (l < 17. || q.y > 51.)
            || (0. ..62.).contains(&t) && (q.y < 15. || (22. ..40.).contains(&t))
            || (17. ..34.).contains(&o)
        {
            return cream;
        }
    }
    if (91. ..96.).contains(&p.y) && p.x.abs() < 140. {
        if p.x.abs() > 31. {
            return cream;
        }
        if (p.x - 0.62 * p.y).rem_euclid(12.) < 6. && p.x.abs() < 21. {
            return sun;
        }
    }
    Vec3::ZERO
}

fn decal(t: f32) -> Frame {
    let mut film = Frame::new(480, 288).unwrap();
    let mut pixels = vec![[0; 4]; 480 * 288];
    pixels.par_iter_mut().enumerate().for_each(|(i, pixel)| {
        let uv = vec2((i % 480) as f32, (i / 480) as f32) + 0.5;
        let p = uv + LO;
        let ink = print(uv - vec2(240., 144.));
        if ink != Vec3::ZERO {
            let light = light(p, t).powf(0.72) * (0.52 + 0.48 * cotton(p));
            let [r, g, b] = byte(ink * light);
            *pixel = [r, g, b, 250];
        }
    });
    film.replace_rgba(pixels.as_flattened()).unwrap();
    film
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut tracker = SurfaceTracker::new(&plate(0.).0, LO, HI, [9, 7])?;
    let lighting = Lighting {
        tone_map: ToneMap::Clip,
        ..Default::default()
    };
    #[cfg(feature = "import")]
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "swatch".to_owned());
    #[cfg(feature = "cli")]
    let mut gif = {
        let file = std::fs::File::create(format!("{path}.gif"))?;
        let mut encoder = gif::Encoder::new(file, WIDTH as u16, HEIGHT as u16, &[])?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        encoder
    };
    let mut errors = Vec::new();
    let mut recovered = 0;
    for frame in 0..FRAMES {
        let t = TAU * frame as f32 / FRAMES as f32;
        let (mut plate, matte) = plate(t);
        let track = tracker.track(&plate)?;
        recovered += track
            .matches
            .iter()
            .filter(|m| m.recovered_after >= 3)
            .count();
        for j in 0..9 {
            for i in 0..15 {
                let uv = vec2(0.15 + 0.05 * i as f32, 0.18 + 0.08 * j as f32);
                let estimate = track.mesh.position(uv).unwrap();
                errors.push(estimate.distance(warp(LO + uv * (HI - LO), t)));
            }
        }
        track
            .mesh
            .composite_masked(&mut plate, &decal(t), 1., &lighting, Some(&matte))?;
        #[cfg(feature = "import")]
        if frame == 16 {
            image::save_buffer_with_format(
                format!("{path}.png"),
                plate.rgba(),
                WIDTH as u32,
                HEIGHT as u32,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            )?;
        }
        #[cfg(feature = "cli")]
        {
            let mut raster = plate.rgba().to_vec();
            let mut gif_frame =
                gif::Frame::from_rgba_speed(WIDTH as u16, HEIGHT as u16, &mut raster, 15);
            gif_frame.delay = 5;
            gif.write_frame(&gif_frame)?;
        }
    }
    errors.sort_by(f32::total_cmp);
    println!("{FRAMES} frames, {recovered} patches recovered after gaps of at least three frames");
    println!(
        "{} pins including hidden regions, mean {:.3} px, p95 {:.3} px",
        errors.len(),
        errors.iter().sum::<f32>() / errors.len() as f32,
        errors[errors.len() * 95 / 100]
    );
    Ok(())
}

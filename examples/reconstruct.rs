//! Recover a moving camera from tracked pixels on a rigid fixture.
//! Run without arguments for a synthetic shot. Pass --fixture to emit those
//! inputs, or tracks.csv width height vertical_fov_degrees for your own clip.
//! Pass --auto for a shot with unknown focal length and barrel distortion.
//! Pass --tangential to include off-axis lens distortion in the same fit.
//! With the import feature, --rectify and --distort warp an image using
//! the focal_px, k1, p1 and p2 columns from the resulting camera table.

use ironshot::{
    Camera, Projection,
    glam::{Vec2, Vec3, vec2, vec3},
    tracking::{FeatureTrack, LensFit, Reconstructor},
};
use std::{collections::BTreeMap, error::Error, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[cfg(feature = "import")]
fn warp_image(args: &[String]) -> Result<()> {
    use ironshot::{Frame, Lighting, ToneMap, tracking::Calibration};

    let [command, input, output, focal, k1, p1, p2] = args else {
        return Err(
            "expected --rectify or --distort followed by input output.png focal_px k1 p1 p2".into(),
        );
    };
    let (w, h) = image::image_dimensions(input)?;
    let lens = Calibration::new([w, h], focal.parse()?, k1.parse()?)
        .with_tangential(p1.parse()?, p2.parse()?);
    let map = if command == "--rectify" {
        lens.rectification_map()?
    } else {
        lens.distortion_map()?
    };
    let mut src = Frame::new(w, h)?;
    src.replace_rgba(image::open(input)?.into_rgba8().as_raw())?;
    let mut dst = Frame::new(w, h)?;
    let view = Lighting {
        tone_map: ToneMap::Clip,
        ..Default::default()
    };
    map.apply(&src, &mut dst, &view)?;
    image::save_buffer_with_format(
        output,
        dst.rgba(),
        w,
        h,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )?;
    Ok(())
}

#[cfg(feature = "import")]
fn detect(paths: &[String]) -> Result<Vec<FeatureTrack>> {
    if !(2..=96).contains(&paths.len()) {
        return Err("provide 2 to 96 ordered image paths".into());
    }
    let (w, h) = image::image_dimensions(&paths[0])?;
    let mut frame = ironshot::Frame::new(w, h)?;
    let mut detector = ironshot::tracking::FeatureDetector::new([w, h], 384)?;
    for path in paths {
        let image = image::open(path)?.into_rgba8();
        if image.dimensions() != (w, h) {
            return Err(format!("{path} does not match the first image size").into());
        }
        frame.replace_rgba(image.as_raw())?;
        detector.push(&frame)?;
    }
    let tracks = detector.finish()?;
    for i in 0..paths.len() {
        if !tracks.iter().any(|track| track.pixels[i].is_some()) {
            return Err(format!("no matches in frame {i}").into());
        }
    }
    eprintln!(
        "{} tracks from {} frames at {w} x {h}",
        tracks.len(),
        paths.len()
    );
    Ok(tracks)
}

fn write_tracks(tracks: &[FeatureTrack]) {
    println!("track,frame,x,y,X,Y,Z");
    for (id, track) in tracks.iter().enumerate() {
        for (i, pixel) in track.pixels.iter().enumerate() {
            if let Some(p) = pixel {
                let control = track
                    .anchor
                    .map_or_else(|| ",,,".into(), |a| format!(",{},{},{}", a.x, a.y, a.z));
                println!("{id},{i},{},{}{control}", p.x, p.y);
            }
        }
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mut fit = LensFit::Fixed;
    let (lens, tracks, reference) = match &args[..] {
        [] => fixture(),
        [option]
            if matches!(
                option.as_str(),
                "--auto" | "--radial-fixture" | "--tangential" | "--tangential-fixture"
            ) =>
        {
            let (mut lens, mut tracks, reference) = fixture();
            fit = if option.starts_with("--tangential") {
                LensFit::FocalRadialTangential
            } else {
                LensFit::FocalAndRadial
            };
            for pixel in tracks
                .iter_mut()
                .flat_map(|t| t.pixels.iter_mut().flatten())
            {
                *pixel = fixture_lens(*pixel, fit);
            }
            if option.ends_with("-fixture") {
                write_tracks(&tracks);
                return Ok(());
            }
            lens.fov_y = 60f32.to_radians();
            eprintln!("Reference shot uses 44 degrees vertical FOV and k1 = -0.18");
            if fit == LensFit::FocalRadialTangential {
                eprintln!("Tangential coefficients p1 = {P1}, p2 = {P2}");
            }
            (lens, tracks, reference)
        }
        [option] if option == "--fixture" => {
            let (_, tracks, _) = fixture();
            write_tracks(&tracks);
            return Ok(());
        }
        #[cfg(feature = "import")]
        [option, ..] if matches!(option.as_str(), "--distort" | "--rectify") => {
            return warp_image(&args);
        }
        #[cfg(feature = "import")]
        [option, paths @ ..] if option == "--detect" => {
            write_tracks(&detect(paths)?);
            return Ok(());
        }
        #[cfg(not(feature = "import"))]
        [option, ..] if matches!(option.as_str(), "--detect" | "--distort" | "--rectify") => {
            return Err("rebuild with --features import for image detection and warping".into());
        }
        [path, w, h, fov] => {
            let degrees = match fov.as_str() {
                "auto" => {
                    fit = LensFit::Focal;
                    60.
                }
                "radial" => {
                    fit = LensFit::FocalAndRadial;
                    60.
                }
                "tangential" => {
                    fit = LensFit::FocalRadialTangential;
                    60.
                }
                _ => fov.parse::<f32>()?,
            };
            (
                Reconstructor::new([w.parse()?, h.parse()?], degrees.to_radians()),
                parse(&std::fs::read_to_string(path)?)?,
                vec![],
            )
        }
        _ => {
            return Err(
                "usage: reconstruct [--fixture | --auto | --radial-fixture | --tangential | --tangential-fixture | tracks.csv width height (fov_y_degrees|auto|radial|tangential)]".into(),
            );
        }
    };

    let start = Instant::now();
    let result = lens.calibrate(&tracks, fit)?;
    eprintln!(
        "{} views, {} landmarks, {}/{} measurements, RMS {:.3} -> {:.3} px, {} updates in {:.1} ms",
        result.cameras.len(),
        result.points.iter().flatten().count(),
        result.accepted,
        result.observations,
        result.initial_rms,
        result.rms,
        result.updates,
        start.elapsed().as_secs_f64() * 1e3,
    );
    if let Some(sigma) = result.lens.focal_sigma_px {
        let lens = result.lens;
        eprintln!(
            "Focal {:.3} px (sigma {sigma:.3}), vertical FOV {:.4} degrees",
            lens.focal_px,
            lens.fov_y().to_degrees()
        );
        if let Some(sigma) = lens.k1_sigma {
            eprintln!("Radial k1 {:.6} (sigma {sigma:.6})", lens.k1);
        }
        if let (Some(s1), Some(s2)) = (lens.p1_sigma, lens.p2_sigma) {
            eprintln!(
                "Tangential p1 {:.6} (sigma {s1:.6}), p2 {:.6} (sigma {s2:.6})",
                lens.p1, lens.p2
            );
        }
    }
    if !reference.is_empty() {
        // The hole center is deliberately absent from the measured features.
        let hole = vec3(30., 15., -24.);
        let mut eye_error = 0f32;
        let mut hole_error = 0f32;
        for (&camera, actual) in result.cameras.iter().zip(reference) {
            eye_error = eye_error.max(camera.eye.distance(actual.eye));
            let marker = camera
                .rays(4. / 3.)
                .project(hole)
                .ok_or("hole behind camera")?;
            let overlay = result
                .lens
                .distort(marker.uv * vec2(1280., 960.))
                .ok_or("outside calibrated lens")?;
            let expected = fixture_lens(pixel(actual, hole), fit);
            hole_error = hole_error.max(overlay.distance(expected));
        }
        eprintln!("Peak camera error {eye_error:.3} mm, held-out hole error {hole_error:.3} px");
    }
    let (header, lens_columns) = if fit == LensFit::Fixed {
        ("", String::new())
    } else if fit == LensFit::FocalRadialTangential {
        let lens = result.lens;
        (
            ",focal_px,k1,p1,p2",
            format!(",{},{},{},{}", lens.focal_px, lens.k1, lens.p1, lens.p2),
        )
    } else {
        (
            ",focal_px,k1",
            format!(",{},{}", result.lens.focal_px, result.lens.k1),
        )
    };
    println!("frame,eye_x,eye_y,eye_z,target_x,target_y,target_z,up_x,up_y,up_z,near,far{header}");
    for (i, c) in result.cameras.iter().enumerate() {
        let [x, y, z] = c.eye.to_array();
        let [tx, ty, tz] = c.target.to_array();
        let [ux, uy, uz] = c.up.to_array();
        println!(
            "{i},{x},{y},{z},{tx},{ty},{tz},{ux},{uy},{uz},{},{}{lens_columns}",
            c.near, c.far
        );
    }
    Ok(())
}

const P1: f32 = 0.012;
const P2: f32 = -0.017;

// Generate the test plate independently of the solver's lens mapping.
fn fixture_lens(p: Vec2, fit: LensFit) -> Vec2 {
    if matches!(fit, LensFit::Fixed | LensFit::Focal) {
        return p;
    }
    let focal = 480. / 22f32.to_radians().tan();
    let delta = p - vec2(640., 480.);
    let [x, y] = (delta / focal).to_array();
    let r2 = x * x + y * y;
    let radial = p - 0.18 * r2 * delta;
    if fit == LensFit::FocalRadialTangential {
        radial
            + focal
                * vec2(
                    2. * P1 * x * y + P2 * (r2 + 2. * x * x),
                    P1 * (r2 + 2. * y * y) + 2. * P2 * x * y,
                )
    } else {
        radial
    }
}

fn parse(text: &str) -> Result<Vec<FeatureTrack>> {
    let mut tracks = BTreeMap::new();
    let mut count = 0;
    for (n, line) in text.lines().enumerate() {
        let fields: Vec<_> = line.split(',').map(str::trim).collect();
        if line.trim().is_empty() || (n == 0 && fields.starts_with(&["track", "frame"])) {
            continue;
        }
        if !matches!(fields.len(), 4 | 7) || fields[0].is_empty() {
            return Err(format!("expected track,frame,x,y[,X,Y,Z] at line {}", n + 1).into());
        }
        let i = fields[1].parse::<usize>()?;
        if i >= 96 {
            return Err("frame index must be in 0..96".into());
        }
        let track = tracks.entry(fields[0]).or_insert_with(|| FeatureTrack {
            pixels: vec![None; 96],
            anchor: None,
        });
        let point = vec2(fields[2].parse()?, fields[3].parse()?);
        if track.pixels[i].replace(point).is_some() {
            return Err(format!("duplicate measurement at line {}", n + 1).into());
        }
        if fields[4..].iter().any(|s| !s.is_empty()) {
            let p = vec3(fields[4].parse()?, fields[5].parse()?, fields[6].parse()?);
            if track.anchor.replace(p).is_some_and(|old| old != p) {
                return Err(format!("conflicting control at line {}", n + 1).into());
            }
        }
        count = count.max(i + 1);
    }
    Ok(tracks
        .into_values()
        .map(|mut track| {
            track.pixels.truncate(count);
            track
        })
        .collect())
}

fn pixel(c: Camera, p: Vec3) -> Vec2 {
    let q = c.view_projection(4. / 3.).project_point3(p);
    vec2((1. + q.x) * 640., (1. - q.y) * 480.)
}

fn fixture() -> (Reconstructor, Vec<FeatureTrack>, Vec<Camera>) {
    let lens = Reconstructor::new([1280, 960], 44f32.to_radians());
    let cameras: Vec<_> = (0..9)
        .map(|i| {
            let t = i as f32 / 8.;
            Camera {
                eye: vec3(
                    -220. + 440. * t,
                    80. + 40. * (4. * t).sin(),
                    650. - 30. * (5. * t).cos(),
                ),
                target: Vec3::ZERO,
                projection: Projection::Perspective { fov_y: lens.fov_y },
                far: 2000.,
                ..Default::default()
            }
        })
        .collect();
    let mut seed = 123u32;
    let mut jitter = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 16777216. - 0.5
    };
    // Machined bosses at five heights, measured in millimeters.
    let tracks = (0..72)
        .map(|k| {
            let p = vec3(
                (k % 9) as f32 * 35. - 140.,
                (k / 9) as f32 * 26. - 91.,
                ((k * k + k / 4) % 5) as f32 * 46. - 92.,
            );
            let anchor = [0, 8, 63, 71].contains(&k).then_some(p);
            let pixels = cameras
                .iter()
                .enumerate()
                .map(|(i, &c)| {
                    if anchor.is_none() && (11 * i + k) % 13 == 0 {
                        return None;
                    }
                    let mut q = pixel(c, p) + vec2(jitter(), jitter());
                    if anchor.is_none() && (k + i * 3) % 17 == 0 {
                        q += vec2(80., 20.);
                    }
                    Some(q)
                })
                .collect();
            FeatureTrack { anchor, pixels }
        })
        .collect();
    (lens, tracks, cameras)
}

//! Estimate motion from surveyed pins or correct a decoded image sequence.
//! Run without arguments for a numerical fixture. See docs/reconstruction.md
//! for the --clip interface and the camera CSV convention.

use ironshot::{
    Camera, Projection,
    glam::{Vec3, vec2, vec3},
    tracking::{Calibration, Pin, RollingShutter},
};
use std::error::Error;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return fixture();
    }
    #[cfg(feature = "import")]
    if args[0] == "--clip" {
        return footage::correct(&args[1..]);
    }
    Err("use --features import and --clip for an image sequence".into())
}

fn fixture() -> Result<()> {
    let lens = Calibration::new([1280, 960], 930., -0.135).with_tangential(0.006, -0.009);
    let sensor = RollingShutter::new(lens, 0.022);
    let pose = Camera {
        eye: Vec3::ZERO,
        target: Vec3::NEG_Z,
        projection: Projection::Perspective {
            fov_y: lens.fov_y(),
        },
        ..Default::default()
    };
    let velocity = vec3(3.2, -0.9, 1.4);
    let omega = vec3(-0.75, 2.2, 0.85);
    let actual = sensor.camera(pose, velocity, omega)?;
    let initial = sensor.camera(
        Camera {
            eye: vec3(0.025, 0.015, 0.03),
            ..pose
        },
        Vec3::ZERO,
        Vec3::ZERO,
    )?;
    let size = vec2(1280., 960.);
    let mut seed = 217u32;
    let mut jitter = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 33554432. - 0.25
    };
    let mut pins = Vec::new();
    for i in 0..140 {
        let point = vec3(
            (i * 29 % 71) as f32 / 18. - 1.92,
            (i * 37 % 53) as f32 / 17. - 1.5,
            -3.6 - (i * 13 % 47) as f32 / 13.,
        );
        let mut raw = actual
            .project(point)
            .ok_or("fixture point off the sensor")?
            + vec2(jitter(), jitter());
        if i % 9 == 0 {
            raw += vec2(72., -54.);
        }
        pins.push(Pin {
            point,
            uv: raw / size,
        });
    }
    let solved = initial.refine(&pins)?;
    let (v, w) = solved.camera.rates();
    let feature = vec3(-1.1, 1.25, -4.2);
    let reference = actual.project(feature).ok_or("missing reference")?;
    let measured = solved.camera.project(feature).ok_or("missing projection")?;
    let still = sensor
        .camera(pose, Vec3::ZERO, Vec3::ZERO)?
        .project(feature)
        .ok_or("missing midpoint")?;
    println!(
        "Kept {}/{} pins, {:.3} px RMS",
        solved.inliers.iter().filter(|&&v| v).count(),
        pins.len(),
        solved.rms
    );
    println!("Linear velocity {v:.3} units/s, angular velocity {w:.3} rad/s");
    println!(
        "Held-out pixel error at the true midpoint {:.3}, rolling estimate {:.3}",
        still.distance(reference),
        measured.distance(reference)
    );
    Ok(())
}

#[cfg(feature = "import")]
mod footage {
    use super::*;
    use ironshot::{
        Frame, Lighting, ToneMap,
        tracking::{FeatureDetector, RollingCamera, RollingSurface, ScanDirection},
    };
    use std::{
        fs,
        io::{BufWriter, Write},
        path::Path,
    };

    fn read_pose_csv(path: &str, sensor: RollingShutter, fps: f64) -> Result<Vec<RollingCamera>> {
        let text = fs::read_to_string(path)?;
        let mut poses = Vec::new();
        let mut rates = Vec::new();
        let mut has_rates = false;
        for line in text.lines().filter(|s| !s.trim().is_empty()) {
            if line.starts_with("frame,") {
                has_rates = line.ends_with(",vx,vy,vz,wx,wy,wz");
                continue;
            }
            let values: Vec<_> = line
                .split(',')
                .map(|s| s.trim().parse::<f32>())
                .collect::<std::result::Result<_, _>>()?;
            let [frame, x, y, z, tx, ty, tz, ux, uy, uz, near, far, ..] = values[..] else {
                return Err("expected the first twelve columns of reconstruct's camera CSV".into());
            };
            if frame != poses.len() as f32 {
                return Err("pose indices must start at zero and increase by one".into());
            }
            if has_rates {
                let [.., vx, vy, vz, wx, wy, wz] = values[12..] else {
                    return Err("missing motion columns".into());
                };
                rates.push((vec3(vx, vy, vz), vec3(wx, wy, wz)));
            }
            poses.push(Camera {
                eye: vec3(x, y, z),
                target: vec3(tx, ty, tz),
                up: vec3(ux, uy, uz),
                near,
                far,
                ..Default::default()
            });
        }
        if !has_rates {
            return Ok(sensor.trajectory(&poses, fps)?);
        }
        Ok(poses
            .into_iter()
            .zip(rates)
            .map(|(pose, (v, w))| sensor.camera(pose, v, w))
            .collect::<std::result::Result<_, _>>()?)
    }

    fn load(path: &str, frame: &mut Frame) -> Result<()> {
        let img = image::open(path)?.into_rgba8();
        if img.dimensions() != (frame.width(), frame.height()) {
            return Err(format!("unexpected resolution for {path}").into());
        }
        frame.replace_rgba(img.as_raw())?;
        Ok(())
    }

    fn surface(
        camera: Camera,
        value: &str,
        points: &[Option<Vec3>],
    ) -> Result<RollingSurface<'static>> {
        if value == "infinity" {
            return Ok(RollingSurface::Infinity);
        }
        let normal = camera.forward();
        let depth = if value == "median" {
            let mut distances: Vec<_> = points
                .iter()
                .flatten()
                .map(|p| (*p - camera.eye).dot(normal))
                .filter(|&z| z > 0.)
                .collect();
            if distances.is_empty() {
                return Err("median needs tracked landmarks".into());
            }
            let i = distances.len() / 2;
            *distances.select_nth_unstable_by(i, f32::total_cmp).1
        } else {
            value.parse::<f32>()?
        };
        if !depth.is_finite() || depth <= 0. {
            return Err("expected a positive reference depth".into());
        }
        Ok(RollingSurface::Plane {
            point: camera.eye + depth * normal,
            normal,
        })
    }

    fn print_pose(i: usize, c: &RollingCamera) {
        let pose = c.midpoint();
        let (v, w) = c.rates();
        print!("{i}");
        for vector in [pose.eye, pose.target, pose.up] {
            print!(",{},{},{}", vector.x, vector.y, vector.z);
        }
        println!(
            ",{},{},{},{},{},{},{},{},{}",
            pose.near,
            pose.far,
            c.shutter().lens.focal_px,
            v.x,
            v.y,
            v.z,
            w.x,
            w.y,
            w.z
        );
    }

    pub(super) fn correct(args: &[String]) -> Result<()> {
        let [
            output,
            fps,
            ms,
            scan,
            focal,
            k1,
            p1,
            p2,
            motion,
            depth,
            paths @ ..,
        ] = args
        else {
            return Err("expected output_dir fps readout_ms scan focal_px k1 p1 p2 track|poses.csv median|infinity|depth frames...".into());
        };
        if paths.len() < 2 {
            return Err("at least two ordered images are required".into());
        }
        let (width, height) = image::image_dimensions(&paths[0])?;
        let size = [width, height];
        let lens = Calibration::new(size, focal.parse()?, k1.parse()?)
            .with_tangential(p1.parse()?, p2.parse()?);
        let mut sensor = RollingShutter::new(lens, ms.parse::<f64>()? * 0.001);
        sensor.direction = match scan.as_str() {
            "down" => ScanDirection::TopToBottom,
            "up" => ScanDirection::BottomToTop,
            "right" => ScanDirection::LeftToRight,
            "left" => ScanDirection::RightToLeft,
            _ => return Err("scan must be down, up, right or left".into()),
        };
        let fps = fps.parse::<f64>()?;
        if !fps.is_finite() || fps <= 0. {
            return Err("expected a positive frame rate".into());
        }
        let mut src = Frame::new(width, height)?;
        let (cameras, points) = if motion == "track" {
            let mut detector = FeatureDetector::new(size, 384)?;
            for path in paths {
                load(path, &mut src)?;
                detector.push(&src)?;
            }
            let result = sensor.reconstruct(&detector.finish()?, fps)?;
            eprintln!(
                "{} passes, {}/{} measurements, {:.3} px RMS",
                result.passes, result.accepted, result.observations, result.rms
            );
            (result.cameras, result.points)
        } else {
            let poses = read_pose_csv(motion, sensor, fps)?;
            if poses.len() != paths.len() {
                return Err("need one pose per image".into());
            }
            (poses, vec![])
        };
        let mut dst = Frame::new(width, height)?;
        let view = Lighting {
            tone_map: ToneMap::Clip,
            ..Default::default()
        };
        fs::create_dir_all(output)?;
        println!(
            "frame,eye_x,eye_y,eye_z,target_x,target_y,target_z,up_x,up_y,up_z,near,far,focal_px,vx,vy,vz,wx,wy,wz"
        );
        for (i, (camera, path)) in cameras.iter().zip(paths).enumerate() {
            load(path, &mut src)?;
            let reference = surface(camera.midpoint(), depth, &points)?;
            camera
                .rectification_map(reference)?
                .apply(&src, &mut dst, &view)?;
            let target = Path::new(output).join(format!("corrected-{i:04}.png"));
            let mut writer = BufWriter::new(fs::File::create_new(target)?);
            image::write_buffer_with_format(
                &mut writer,
                dst.rgba(),
                width,
                height,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            )?;
            writer.flush()?;
            print_pose(i, camera);
        }
        Ok(())
    }
}

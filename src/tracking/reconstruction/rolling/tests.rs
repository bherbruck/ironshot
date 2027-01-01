use super::*;
use crate::{Frame, Lighting, ToneMap, tracking::Pin};
use glam::{Quat, vec2, vec3};

const V: Vec3 = vec3(3.2, -0.9, 1.4);
const W: Vec3 = vec3(-0.75, 2.2, 0.85);
const SIZE: Vec2 = vec2(1280., 960.);
const READOUT: f64 = 0.022;

fn shutter() -> RollingShutter {
    RollingShutter::new(
        Calibration::new([1280, 960], 930., -0.135).with_tangential(0.006, -0.009),
        READOUT,
    )
}

fn pose(t: f32) -> Camera {
    let eye = V * t;
    let q = Quat::from_scaled_axis(W * t);
    Camera {
        eye,
        target: eye + q * Vec3::NEG_Z,
        up: q * Vec3::Y,
        projection: Projection::Perspective {
            fov_y: shutter().lens.fov_y(),
        },
        ..Default::default()
    }
}

fn points() -> Vec<Vec3> {
    (0..140)
        .map(|i| {
            vec3(
                (i * 29 % 71) as f32 / 18. - 1.92,
                (i * 37 % 53) as f32 / 17. - 1.5,
                -3.6 - (i * 13 % 47) as f32 / 13.,
            )
        })
        .collect()
}

// Independent reference. Iterate the camera's pinhole renderer at the
// physical line time, using the public calibration on the projected UV.
fn reference(shutter: RollingShutter, point: Vec3) -> Vec2 {
    let mut pixel = SIZE * 0.5;
    for _ in 0..12 {
        let t = match shutter.direction {
            ScanDirection::TopToBottom => pixel.y / SIZE.y - 0.5,
            ScanDirection::BottomToTop => 0.5 - pixel.y / SIZE.y,
            ScanDirection::LeftToRight => pixel.x / SIZE.x - 0.5,
            ScanDirection::RightToLeft => 0.5 - pixel.x / SIZE.x,
        } * shutter.readout_seconds as f32;
        let ideal = pose(t).rays(4. / 3.).project(point).unwrap().uv * SIZE;
        pixel = shutter.lens.distort(ideal).unwrap();
    }
    pixel
}

#[test]
fn stays_consistent_with_the_sensor_line_and_world_ray_in_each_direction() {
    for direction in [
        ScanDirection::TopToBottom,
        ScanDirection::BottomToTop,
        ScanDirection::RightToLeft,
        ScanDirection::LeftToRight,
    ] {
        let sensor = RollingShutter {
            direction,
            ..shutter()
        };
        let camera = sensor.camera(pose(0.), V, W).unwrap();
        for p in points() {
            let expected = reference(sensor, p);
            let raw = camera.project(p).unwrap();
            assert!(raw.distance(expected) < 0.001);
            let (eye, ray) = camera.ray(raw).unwrap();
            let actual = pose(camera.time_offset(raw).unwrap() as f32);
            assert!(eye.distance(actual.eye) < 1e-6);
            assert!(ray.distance((p - eye).normalize()) < 1e-6);
            let instantaneous = camera.at_pixel(raw).unwrap();
            assert!(instantaneous.forward().distance(actual.forward()) < 1e-6);
            let depth = (p - eye).dot(instantaneous.forward());
            let corrected = camera.rectify(raw, Some(depth)).unwrap();
            let middle = pose(0.).rays(4. / 3.).project(p).unwrap().uv * SIZE;
            assert!(corrected.distance(middle) < 0.001);
        }
    }
}

#[test]
fn trajectory_recovers_world_rates_at_both_endpoints_and_between() {
    let poses: Vec<_> = (-3..=3).map(|i| pose(i as f32 / 30.)).collect();
    let clip = shutter().trajectory(&poses, 30.).unwrap();
    for (c, mid) in clip.iter().zip(poses) {
        let (velocity, omega) = c.rates();
        assert!(velocity.distance(V) < 1e-5 && omega.distance(W) < 1e-5);
        assert!(c.midpoint().forward().distance(mid.forward()) < 1e-6);
        assert_eq!(c.midpoint().eye, mid.eye);
    }
}

fn surveyed(noise: bool) -> Vec<Pin> {
    let mut seed = 217u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 16777216. - 0.5
    };
    points()
        .into_iter()
        .enumerate()
        .map(|(i, point)| {
            let mut raw = reference(shutter(), point);
            if noise {
                raw += vec2(random(), random()) * 0.5;
                if i % 9 == 0 {
                    raw += vec2(72., -54.);
                }
            }
            Pin {
                point,
                uv: raw / SIZE,
            }
        })
        .collect()
}

#[test]
fn solve_pose_and_velocity_from_noisy_raw_correspondences_with_false_matches() {
    let initial = shutter()
        .camera(pose(0.006), Vec3::ZERO, Vec3::ZERO)
        .unwrap();
    for noise in [false, true] {
        let pins = surveyed(noise);
        let recovered = initial.refine(&pins).unwrap();
        let (v, w) = recovered.camera.rates();
        let eye = recovered.camera.midpoint().eye.length();
        let count = recovered.inliers.iter().filter(|&&b| b).count();
        eprintln!(
            "rolling noise={noise} {count} pins rms {:.6}, eye {:.6}, velocity {:.6}, omega {:.6}",
            recovered.rms,
            eye,
            v.distance(V),
            w.distance(W)
        );
        if noise {
            assert_eq!(count, 124);
            for (i, kept) in recovered.inliers.iter().enumerate() {
                assert_eq!(*kept, i % 9 != 0);
            }
            assert!(
                eye < 0.003 && v.distance(V) < 0.25 && w.distance(W) < 0.06 && recovered.rms < 0.25
            );
            let repeat = initial.refine(&pins).unwrap();
            assert_eq!(recovered.camera.rates(), repeat.camera.rates());
        } else {
            assert_eq!(count, pins.len());
            assert!(
                eye < 1e-5
                    && v.distance(V) < 0.001
                    && w.distance(W) < 0.001
                    && recovered.rms < 0.001
            );
        }
    }
}

#[test]
fn known_motion_disambiguates_a_small_pose_fit() {
    let known = shutter().camera(pose(-0.003), V, W).unwrap();
    let pins = surveyed(false);
    let fit = known.refine_pose(&pins[..8]).unwrap();
    assert!(fit.rms < 0.001);
    assert!(fit.camera.midpoint().eye.length() < 1e-5);
    assert_eq!(fit.camera.rates(), (V, W));
    assert!(matches!(
        known.refine(&pins[..8]),
        Err(RollingError::Support)
    ));
}

#[test]
fn rejects_singular_or_ambiguous_motion_and_unusable_inputs() {
    let mut sensor = shutter();
    let global = RollingShutter::new(sensor.lens, 0.)
        .camera(pose(0.), V, W)
        .unwrap();
    assert_eq!(global.rates(), (Vec3::ZERO, Vec3::ZERO));
    assert!(global.refine(&surveyed(false)).is_err());
    assert!(sensor.trajectory(&[pose(0.)], 30.).is_err());
    assert!(sensor.trajectory(&[pose(0.), pose(0.)], 0.).is_err());
    assert!(sensor.camera(pose(0.).orthographic(), V, W).is_err());
    assert!(sensor.camera(pose(0.), V, Vec3::NAN).is_err());
    assert!(sensor.camera(pose(0.), V, W * 500.).is_err());
    let camera = sensor.camera(pose(0.), V, W).unwrap();
    assert!(camera.ray(-Vec2::ONE).is_none());
    assert!(camera.project(Vec3::Z).is_none());
    let pinned = surveyed(false);
    assert!(camera.refine(&vec![pinned[0]; 20]).is_err());
    let mut same_line = pinned.clone();
    for p in &mut same_line {
        p.uv.y = 0.5;
    }
    assert!(camera.refine(&same_line).is_err());
    sensor.readout_seconds = -0.01;
    assert!(sensor.camera(pose(0.), V, W).is_err());
}

#[test]
fn plane_and_depth_warps_correct_a_known_translation_with_transparent_edges() {
    let lens = Calibration::new([80, 60], 80., 0.);
    let sensor = RollingShutter::new(lens, 0.025);
    let c = sensor.camera(pose(0.), Vec3::X * 24., Vec3::ZERO).unwrap();
    let mut src = Frame::new(80, 60).unwrap();
    src.enable_linear();
    src.rgba.fill(255);
    for (i, p) in src.linear.iter_mut().enumerate() {
        *p = vec3((i % 80) as f32 + 0.5, (i / 80) as f32 + 0.5, 2.);
    }
    let mut dst = src.clone();
    let view = Lighting {
        tone_map: ToneMap::Clip,
        ..Default::default()
    };
    let plane = RollingSurface::Plane {
        point: Vec3::NEG_Z * 4.,
        normal: Vec3::Z,
    };
    let depths = vec![4.; 4800];
    for surface in [plane, RollingSurface::Depth(&depths)] {
        let map = c.rectification_map(surface).unwrap();
        map.apply(&src, &mut dst, &view).unwrap();
        for y in 0..60 {
            let shift = 12. * ((y as f32 + 0.5) / 60. - 0.5);
            assert!((dst.linear[y * 80 + 40].x - (40.5 - shift)).abs() < 1e-5);
        }
        assert_eq!(dst.rgba[79 * 4 + 3], 0);
        c.distortion_map(surface)
            .unwrap()
            .apply(&src, &mut dst, &view)
            .unwrap();
        assert_eq!(dst.rgba[3], 0);
        assert!((dst.linear[40].x - 34.6).abs() < 1e-5);
    }
    c.rectification_map(RollingSurface::Infinity)
        .unwrap()
        .apply(&src, &mut dst, &view)
        .unwrap();
    assert!(dst.linear[40].distance(src.linear[40]) < 1e-5);
    let mut render = Frame::new(80, 60).unwrap();
    let projection = c.midpoint().view_projection(render.aspect());
    render
        .depth
        .fill(projection.project_point3(Vec3::NEG_Z * 4.).z);
    render.depth[39] = f32::INFINITY;
    c.rectification_from_render(&render)
        .unwrap()
        .apply(&src, &mut dst, &view)
        .unwrap();
    assert_eq!(dst.rgba[4 * 39 + 3], 0);
    assert!((dst.linear[40].x - 46.4).abs() < 0.0005);
    assert!(
        c.rectification_from_render(&Frame::new(40, 30).unwrap())
            .is_err()
    );
    assert!(
        c.rectification_map(RollingSurface::Depth(&depths[..400]))
            .is_err()
    );
}

#[test]
fn calibrated_sequence_reduces_observed_skew_using_reconstructed_depth() {
    use super::super::{FeatureTrack, Reconstructor};
    let sensor = shutter();
    let fps = 24.;
    let velocity = vec3(5., 0.5, 0.2);
    let omega = vec3(0., 1., 0.12);
    let mut tracks = Vec::new();
    let mut centers = Vec::new();
    for i in 0..9 {
        let t = (i as f32 - 4.) / fps as f32;
        let eye = velocity * t;
        let q = Quat::from_scaled_axis(omega * t);
        centers.push(Camera {
            eye,
            target: eye - q * Vec3::Z,
            up: q * Vec3::Y,
            ..pose(0.)
        });
    }
    let moving: Vec<_> = centers
        .iter()
        .map(|&p| sensor.camera(p, velocity, omega).unwrap())
        .collect();
    for (j, point) in points().into_iter().take(85).enumerate() {
        let pixels = moving.iter().map(|c| c.project(point)).collect();
        tracks.push(FeatureTrack {
            pixels,
            anchor: [1, 10, 21, 32, 43, 54, 65].contains(&j).then_some(point),
        });
    }
    let mut ideal = tracks.clone();
    for t in &mut ideal {
        for p in &mut t.pixels {
            *p = p.and_then(|x| sensor.lens.undistort(x));
        }
    }
    let single = Reconstructor::new(sensor.lens.size, sensor.lens.fov_y()).solve(&ideal);
    let solved = sensor.reconstruct(&tracks, fps).unwrap();
    let max_error = solved
        .cameras
        .iter()
        .zip(&centers)
        .map(|(c, g)| c.midpoint().eye.distance(g.eye))
        .fold(0f32, f32::max);
    eprintln!(
        "midpoint only {:?}, rolling {} of {} rms {} passes {} eye {}",
        single.as_ref().map(|r| r.rms),
        solved.accepted,
        solved.observations,
        solved.rms,
        solved.passes,
        max_error
    );
    assert!(solved.rms < 0.1 && solved.passes > 0 && solved.accepted > 730 && max_error < 0.005);
    assert!(solved.rms < single.unwrap().rms * 0.05);

    // A modest amount of noise and a badly mismatched observation on each
    // of several tracks must not pull the result toward those wrong pixels.
    for (j, track) in tracks.iter_mut().enumerate() {
        for (i, pixel) in track.pixels.iter_mut().enumerate() {
            let Some(p) = pixel else { continue };
            let phase = (37 * i + 61 * j) as f32 * 0.173;
            *p += vec2(phase.sin(), phase.cos()) * 0.15;
            if j % 7 == 0 && i == 3 {
                *p += vec2(70., -30.);
            }
        }
    }
    let moving = sensor.reconstruct(&tracks, fps).unwrap();
    eprintln!(
        "noisy rolling {} of {} rms {} passes {}",
        moving.accepted, moving.observations, moving.rms, moving.passes
    );
    assert!(moving.rms < 0.25 && moving.accepted >= 746);
    for k in (0..85).step_by(7) {
        assert!(!moving.inliers[k][3]);
    }
}

#[test]
fn nonlinear_warp_matches_raw_projection_and_spatially_varying_depth() {
    let sensor = RollingShutter {
        lens: Calibration::new([97, 81], 93., -0.09).with_tangential(0.015, -0.022),
        readout_seconds: 0.023,
        direction: ScanDirection::LeftToRight,
    };
    let c = sensor.camera(pose(0.), V, W).unwrap();
    let mut src = Frame::new(97, 81).unwrap();
    src.enable_linear();
    src.rgba.fill(255);
    for (i, p) in src.linear.iter_mut().enumerate() {
        *p = vec3((i % 97) as f32 + 0.5, (i / 97) as f32 + 0.5, 1.);
    }
    let mut dst = src.clone();
    let view = Lighting {
        tone_map: ToneMap::Clip,
        ..Default::default()
    };
    let mut depth: Vec<_> = (0..src.linear.len())
        .map(|i| if i % 97 < 43 { 2.5 } else { 6. })
        .collect();
    depth[30 * 97 + 30] = f32::NAN;
    let surface = RollingSurface::Depth(&depth);
    c.rectification_map(surface)
        .unwrap()
        .apply(&src, &mut dst, &view)
        .unwrap();
    assert_eq!(dst.rgba[4 * (30 * 97 + 30) + 3], 0);
    for i in [22 * 97 + 20, 18 * 97 + 66, 67 * 97 + 30, 48 * 97 + 59] {
        let ideal = src.linear[i].truncate();
        let (origin, ray) = c
            .midpoint()
            .rays(97. / 81.)
            .ray((ideal / vec2(97., 81.) * 2. - 1.) * vec2(1., -1.));
        let point = origin + ray * (depth[i] / ray.dot(c.midpoint().forward()));
        let raw = c.project(point).unwrap();
        assert!(raw.distance(dst.linear[i].truncate()) < 0.0001);
    }
    c.distortion_map(surface)
        .unwrap()
        .apply(&src, &mut dst, &view)
        .unwrap();
    for i in [22 * 97 + 20, 18 * 97 + 66, 67 * 97 + 30, 48 * 97 + 59] {
        let raw = src.linear[i].truncate();
        let ideal = c.rectify(raw, Some(depth[i])).unwrap();
        assert!(ideal.distance(dst.linear[i].truncate()) < 0.0001);
    }
}

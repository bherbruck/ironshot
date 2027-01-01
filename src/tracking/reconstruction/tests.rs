use super::*;
use glam::{vec2, vec3};

#[test]
fn decoded_plate_sequence_recovers_a_lateral_dolly_without_pins() {
    // A pinhole camera traveling along X sees each front-facing tile
    // move by f * baseline / depth pixels. The tiles span seven depths.
    let mut frames = Vec::new();
    for i in 0..5 {
        let mut frame = crate::Frame::new(480, 320).unwrap();
        let mut seed = 17u32;
        for k in 0..24 {
            let shift = i * (4 + (k * 3) % 7);
            let left = 54 + (k % 6) * 74 - shift;
            let top = 22 + (k / 6) * 76;
            for y in top..top + 34 {
                for x in left..left + 34 {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let offset = 4 * (y * 480 + x);
                    let gray = (seed >> 24) as u8;
                    frame.rgba[offset..offset + 4].copy_from_slice(&[gray, gray, gray, 255]);
                }
            }
        }
        frames.push(frame);
    }
    let lens = Reconstructor::new([480, 320], 0.8);
    let tracks = lens.detect(&frames, 256).unwrap();
    let model = lens.solve(&tracks).unwrap();
    let [a, b] = model.seed_views;
    for (i, camera) in model.cameras.iter().enumerate() {
        let expected = (i as f32 - a as f32) / (b - a) as f32;
        assert!(camera.eye.distance(Vec3::X * expected) < 0.005);
    }
    assert!(model.accepted > 300 && model.rms < 0.1);
}

fn lens() -> Reconstructor {
    Reconstructor::new([1280, 960], 0.83)
}

fn cameras() -> Vec<Camera> {
    (0..7)
        .map(|i| {
            let t = i as f32 / 6.;
            Camera {
                eye: vec3(
                    -1.16 + 2.37 * t,
                    0.45 + 0.21 * (4. * t).sin(),
                    3.3 - 0.15 * (5. * t).cos(),
                ),
                target: vec3(0.02 * t, 0.03, 0.),
                up: vec3(t * 0.1, 1., 0.),
                projection: Projection::Perspective {
                    fov_y: lens().fov_y,
                },
                ..Default::default()
            }
        })
        .collect()
}

fn points() -> Vec<Vec3> {
    (0..70)
        .map(|i| {
            vec3(
                (i * 11 % 37) as f32 / 24. - 0.74,
                (i * 17 % 43) as f32 / 40. - 0.48,
                (i * 13 % 47) as f32 / 34. - 0.65,
            )
        })
        .collect()
}

fn project(camera: Camera, p: Vec3) -> Vec2 {
    let ndc = camera.view_projection(1280. / 960.).project_point3(p);
    vec2((1. + ndc.x) * 640., (1. - ndc.y) * 480.)
}

fn measure(poses: &[Camera], points: &[Vec3]) -> Vec<FeatureTrack> {
    points
        .iter()
        .map(|&p| FeatureTrack {
            anchor: None,
            pixels: poses.iter().map(|c| Some(project(*c, p))).collect(),
        })
        .collect()
}

fn noisy() -> Vec<FeatureTrack> {
    let mut tracks = measure(&cameras(), &points());
    let mut seed = 7u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 16777216. - 0.5
    };
    for (j, t) in tracks.iter_mut().enumerate() {
        for (i, p) in t.pixels.iter_mut().enumerate() {
            let noise = vec2(random(), random());
            if j >= 7 && (i + j * 11) % 9 == 0 {
                *p = None;
            }
            if let Some(p) = p {
                *p += noise;
                if j >= 7 && (i * 7 + j) % 11 == 0 {
                    *p += vec2(117., -54.);
                }
            }
        }
    }
    tracks
}

#[test]
fn two_views_recover_metric_structure_up_to_the_unit_baseline() {
    let poses = cameras();
    let pair = [poses[0], poses[6]];
    let tracks = measure(&pair, &points());
    let model = lens().solve(&tracks).unwrap();
    eprintln!(
        "two views {:.6} -> {:.6} px, {} accepted",
        model.initial_rms, model.rms, model.accepted
    );
    assert_eq!(model.accepted, 140);
    assert!(model.rms < 0.001);
    assert!(model.cameras[0].eye.length() < 1e-5);
    assert!(model.cameras[0].forward().distance(Vec3::NEG_Z) < 1e-5);
    assert!((model.cameras[1].eye.length() - 1.).abs() < 1e-5);
    let base = pair[0].eye.distance(pair[1].eye);
    for (t, p) in tracks.iter().zip(&model.points) {
        for (i, c) in model.cameras.iter().enumerate() {
            assert!(project(*c, p.unwrap()).distance(t.pixels[i].unwrap()) < 0.005);
        }
    }
    let physical = points();
    for i in 1..physical.len() {
        let expected = physical[0].distance(physical[i]) / base;
        let solved = model.points[0].unwrap().distance(model.points[i].unwrap());
        assert!((solved - expected).abs() < 1e-4);
    }
}

#[test]
fn seven_view_bundle_handles_missing_measurements_and_bad_matches() {
    let tracks = noisy();
    let model = lens().solve(&tracks).unwrap();
    eprintln!(
        "free {:.4} -> {:.4} px after {} updates, {}/{}",
        model.initial_rms, model.rms, model.updates, model.accepted, model.observations
    );
    assert!(model.rms < 0.48 && model.rms.powi(2) < model.initial_rms.powi(2) * 0.9);
    assert!(model.updates > 0 && model.accepted > 370);
    for (j, row) in model.inliers.iter().enumerate() {
        for (i, &used) in row.iter().enumerate() {
            if tracks[j].pixels[i].is_none() || (j >= 7 && (i * 7 + j) % 11 == 0) {
                assert!(!used);
            }
        }
    }
}

#[test]
fn surveyed_controls_align_the_camera_path_to_the_model() {
    let truth = points();
    let mut tracks = noisy();
    for j in [0, 2, 4, 6] {
        tracks[j].anchor = Some(truth[j]);
    }
    let result = lens().solve(&tracks).unwrap();
    let max_eye = result
        .cameras
        .iter()
        .zip(cameras())
        .map(|(a, b)| a.eye.distance(b.eye))
        .fold(0f32, f32::max);
    let mut count = 0;
    let mut error = 0.;
    for (i, &p) in result.points.iter().enumerate() {
        if let Some(p) = p {
            count += 1;
            error += p.distance_squared(truth[i]);
            if let Some(anchor) = tracks[i].anchor {
                assert_eq!(anchor, p);
            }
        }
    }
    let rms = (error / count as f32).sqrt();
    eprintln!(
        "anchored {:.4} -> {:.4} px, maximum eye {max_eye:.6}, {count} points RMS {rms:.6}",
        result.initial_rms, result.rms
    );
    assert!(result.rms < 0.5 && max_eye < 0.025 && rms < 0.012 && count >= 68);
    let repeat = lens().solve(&tracks).unwrap();
    assert_eq!(result.cameras, repeat.cameras);
    assert_eq!(result.points, repeat.points);
}

#[test]
fn a_mislabeled_survey_point_cannot_shift_the_entire_shot() {
    let truth = points();
    let mut tracks = noisy();
    for j in 0..7 {
        tracks[j].anchor = Some(truth[j]);
    }
    tracks[2].anchor = Some(truth[2] + vec3(3., -4., 7.));
    let result = lens().solve(&tracks).unwrap();
    assert_eq!(result.points[2], None);
    assert!(!result.inliers[2].contains(&true));
    for (recovered, expected) in result.cameras.iter().zip(cameras()) {
        assert!(recovered.eye.distance(expected.eye) < 0.02);
    }
}

#[test]
fn pure_rotation_and_coplanar_points_cannot_seed_a_reconstruction() {
    let pair = &cameras()[..2];
    let mut second = pair[0];
    second.target += Vec3::X * 0.28;
    let spin = measure(&[pair[0], second], &points());
    let plane = measure(
        pair,
        &points()
            .into_iter()
            .map(|p| p.with_z(0.))
            .collect::<Vec<_>>(),
    );
    for tracks in [spin, plane] {
        assert!(matches!(
            lens().solve(&tracks),
            Err(ReconstructionError::Baseline)
        ));
    }
}

#[test]
fn tiny_baseline_with_subpixel_noise_is_rejected() {
    let first = cameras()[0];
    let second = Camera {
        eye: first.eye + Vec3::X * 0.0002,
        target: first.target + Vec3::X * 0.09,
        ..first
    };
    let mut tracks = measure(&[first, second], &points());
    for (i, t) in tracks.iter_mut().enumerate() {
        let phase = i as f32 * 2.713;
        *t.pixels[1].as_mut().unwrap() += vec2(phase.sin(), phase.cos()) * 0.4;
    }
    assert!(matches!(
        lens().solve(&tracks),
        Err(ReconstructionError::Baseline)
    ));
}

#[test]
fn new_landmarks_are_triangulated_when_intermediate_views_arrive() {
    let real = points();
    let mut tracks = measure(&cameras(), &real);
    for track in &mut tracks[55..] {
        track.pixels[0] = None;
        track.pixels[6] = None;
    }
    tracks[69].pixels.fill(None);
    tracks[69].pixels[3] = Some(Vec2::ONE);
    for i in [0, 2, 4] {
        tracks[i].anchor = Some(real[i]);
    }
    let solved = lens().solve(&tracks).unwrap();
    assert!(solved.points[69].is_none());
    for (&point, expected) in solved.points.iter().zip(real).take(69) {
        assert!(point.unwrap().distance(expected) < 0.0001);
    }
}

#[test]
fn invalid_inputs_missing_views_and_ambiguous_controls_are_rejected() {
    let mut tracks = measure(&cameras()[..3], &points());
    tracks[0].pixels[0] = Some(Vec2::NAN);
    assert!(matches!(
        lens().solve(&tracks),
        Err(ReconstructionError::Input)
    ));
    tracks[0].pixels[0] = None;
    for t in &mut tracks {
        t.pixels[1] = None;
    }
    assert!(matches!(
        lens().solve(&tracks),
        Err(ReconstructionError::View(1))
    ));
    let mut tracks = measure(&cameras()[..2], &points());
    for (i, t) in tracks.iter_mut().enumerate().take(3) {
        t.anchor = Some(Vec3::X * i as f32);
    }
    assert!(matches!(
        lens().solve(&tracks),
        Err(ReconstructionError::Anchors)
    ));
}

#[test]
fn focal_length_is_observable_from_noisy_convergent_views() {
    let tracks = noisy();
    let mut guess = lens();
    guess.fov_y = 63f32.to_radians();
    let result = guess.calibrate(&tracks, LensFit::Focal).unwrap();
    eprintln!(
        "focal {:?} RMS {} accepted {}",
        result.lens, result.rms, result.accepted
    );
    assert!((result.lens.fov_y() - lens().fov_y).abs() < 0.012);
    assert!(
        result
            .lens
            .focal_sigma_px
            .is_some_and(|v| v > 0. && v < 20.)
    );
    assert!(result.lens.k1_sigma.is_none());
    assert!(result.rms < 0.4);
}

#[test]
fn self_calibration_rejects_parallel_motion() {
    let mut poses = cameras();
    for (i, c) in poses.iter_mut().enumerate() {
        c.eye = vec3(i as f32 * 0.12, 0., 3.);
        c.target = c.eye - Vec3::Z;
        c.up = Vec3::Y;
    }
    let tracks = measure(&poses, &points());
    assert!(matches!(
        lens().calibrate(&tracks, LensFit::Focal),
        Err(ReconstructionError::Calibration)
    ));
}

#[test]
fn radial_fit_uses_raw_pixels_and_recovers_a_surveyed_trajectory() {
    let real = points();
    let ground = Calibration {
        size: lens().size,
        focal_px: 480. / (0.5 * lens().fov_y as f64).tan(),
        k1: -0.17,
        focal_sigma_px: None,
        k1_sigma: None,
    };
    let mut tracks = noisy();
    for (k, t) in tracks.iter_mut().enumerate() {
        if [0, 2, 4, 6].contains(&k) {
            t.anchor = Some(real[k]);
        }
        for p in t.pixels.iter_mut().flatten() {
            *p = ground.distort(*p).unwrap();
        }
    }
    let mut guess = lens();
    guess.fov_y = 55f32.to_radians();
    let model = guess.calibrate(&tracks, LensFit::FocalAndRadial).unwrap();
    let lens = model.lens;
    eprintln!(
        "radial {lens:?} RMS {} accepted {}",
        model.rms, model.accepted
    );
    assert!((lens.focal_px - ground.focal_px).abs() < 12.);
    assert!((lens.k1 - ground.k1).abs() < 0.02);
    assert!(lens.k1_sigma.is_some_and(|s| s > 0. && s < 0.02));
    assert!(model.rms < 0.42 && model.accepted > 395);
    for (a, b) in model.cameras.iter().zip(cameras()) {
        assert!(a.eye.distance(b.eye) < 0.035);
    }
    for pixel in [Vec2::ZERO, vec2(640., 480.), vec2(935., 381.)] {
        let warped = lens.distort(pixel).unwrap();
        assert!(lens.undistort(warped).unwrap().distance(pixel) < 1e-3);
    }
}

#[test]
fn unanchored_radial_fit_supports_positive_and_negative_coefficients() {
    let focal = 480. / (0.5 * lens().fov_y as f64).tan();
    for k1 in [-0.29, 0.27] {
        let ground = Calibration::new([1280, 960], focal, k1);
        let mut tracks = measure(&cameras(), &points());
        for t in &mut tracks {
            for p in t.pixels.iter_mut().flatten() {
                *p = ground.distort(*p).unwrap();
            }
        }
        let mut guess = lens();
        guess.fov_y = 61f32.to_radians();
        let solved = guess.calibrate(&tracks, LensFit::FocalAndRadial).unwrap();
        eprintln!(
            "k1 {k1} -> {:?} {} {}",
            solved.lens, solved.rms, solved.accepted
        );
        assert!((solved.lens.focal_px - focal).abs() < 0.1);
        assert!((solved.lens.k1 - k1).abs() < 0.0001);
        assert!(solved.rms < 0.0005 && solved.accepted == 490);
    }
}

#[test]
fn calibration_rejects_undersampled_views_and_radial_folds() {
    let lens = lens();
    let tracks = measure(&cameras()[..2], &points());
    assert!(matches!(
        lens.calibrate(&tracks, LensFit::Focal),
        Err(ReconstructionError::Input)
    ));
    let lens = Calibration::new([200, 200], 80., -0.5);
    assert!(lens.distort(Vec2::ZERO).is_none());
    assert!(lens.undistort(Vec2::ZERO).is_none());
    assert!(lens.undistort(Vec2::NAN).is_none());
    let lens = Calibration::new([200, 200], f64::NAN, 0.);
    assert!(lens.distortion_map().is_err());
}

#[test]
fn self_calibration_handles_wide_and_long_lenses() {
    let mut guess = lens();
    guess.fov_y = 60f32.to_radians();
    for degrees in [29f32, 78., 92.] {
        let fov_y = degrees.to_radians();
        let mut poses = cameras();
        for camera in &mut poses {
            camera.projection = Projection::Perspective { fov_y };
        }
        let mut tracks = measure(&poses, &points());
        for (k, track) in tracks.iter_mut().enumerate() {
            for (i, pixel) in track.pixels.iter_mut().enumerate() {
                let phase = (k * 13 + i * 37) as f32 * 3.147;
                let p = pixel.unwrap();
                *pixel = (p.min_element() >= 0. && p.cmplt(vec2(1280., 960.)).all())
                    .then(|| p + vec2(phase.sin(), phase.cos()) * 0.2);
            }
        }
        let model = guess.calibrate(&tracks, LensFit::Focal).unwrap();
        eprintln!(
            "{degrees} degrees -> {:?} RMS {} accepted {}",
            model.lens, model.rms, model.accepted
        );
        assert!((model.lens.fov_y().to_degrees() - degrees).abs() < 1.);
    }
}

#[test]
fn noisy_parallel_motion_does_not_establish_focal_length() {
    let mut poses = cameras();
    for (i, c) in poses.iter_mut().enumerate() {
        c.eye = vec3(i as f32 * 0.12, 0., 3.);
        c.target = c.eye - Vec3::Z;
        c.up = Vec3::Y;
    }
    let mut tracks = measure(&poses, &points());
    for (k, t) in tracks.iter_mut().enumerate() {
        for (j, p) in t.pixels.iter_mut().enumerate() {
            let phase = (k * 751 + j * 53) as f32 * 0.35021;
            *p.as_mut().unwrap() += vec2(phase.sin(), phase.cos()) * 0.5;
        }
    }
    let result = lens().calibrate(&tracks, LensFit::Focal);
    eprintln!("parallel noisy {:?}", result.as_ref().map(|r| r.lens));
    assert!(result.is_err());
}

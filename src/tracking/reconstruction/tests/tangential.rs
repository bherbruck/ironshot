use super::*;

/// Generate measured coordinates independently of the solver and inverse map.
fn plate(lens: Calibration, pixel: Vec2) -> Vec2 {
    let center = DVec2::from_array(lens.size.map(f64::from)) * 0.5;
    let [x, y] = ((pixel.as_dvec2() - center) / lens.focal_px).to_array();
    let r2 = x * x + y * y;
    let scale = 1. + lens.k1 * r2;
    let warped = DVec2::new(
        scale * x + 2. * lens.p1 * x * y + lens.p2 * (r2 + 2. * x * x),
        scale * y + lens.p1 * (r2 + 2. * y * y) + 2. * lens.p2 * x * y,
    );
    (center + lens.focal_px * warped).as_vec2()
}

fn ground(k1: f64, p1: f64, p2: f64) -> Calibration {
    let focal = 480. / (0.5 * lens().fov_y as f64).tan();
    Calibration::new(lens().size, focal, k1).with_tangential(p1, p2)
}

fn warp(lens: Calibration, tracks: &mut [FeatureTrack]) {
    for p in tracks
        .iter_mut()
        .flat_map(|t| t.pixels.iter_mut().flatten())
    {
        *p = plate(lens, *p);
    }
}

#[test]
fn brown_projection_and_inverse_follow_the_image_y_down_convention() {
    for params in [
        (0., 0.013, 0.),
        (0., 0., -0.03),
        (-0.21, -0.021, 0.015),
        (0.32, 0.035, -0.031),
    ] {
        let lens = ground(params.0, params.1, params.2);
        for j in 0..=12 {
            for i in 0..=16 {
                let ideal = vec2(i as f32 * 80., j as f32 * 80.);
                let raw = plate(lens, ideal);
                assert!(lens.distort(ideal).unwrap().distance(raw) < 0.0002);
                assert!(lens.undistort(raw).unwrap().distance(ideal) < 0.0002);
            }
        }
    }
}

#[test]
fn lens_jacobian_matches_central_differences() {
    let lens = Intrinsics {
        gain: 1.2,
        k1: -0.17,
        p1: 0.018,
        p2: -0.009,
    };
    for p in [DVec2::ZERO, DVec2::new(-0.35, 0.49), DVec2::new(0.58, -0.1)] {
        let (_, spatial, columns) = lens.derivatives(p).unwrap();
        let eps = 1e-6;
        for (i, analytic) in [spatial.x_axis, spatial.y_axis]
            .into_iter()
            .chain(columns)
            .enumerate()
        {
            let project = |d: f64| {
                let mut location = p;
                let mut l = lens;
                match i {
                    0 | 1 => location[i] += d,
                    2 => l.gain *= d.exp(),
                    3 => l.k1 += d,
                    4 => l.p1 += d,
                    5 => l.p2 += d,
                    _ => unreachable!(),
                }
                l.distort(location).unwrap()
            };
            let numerical = (project(eps) - project(-eps)) / (2. * eps);
            assert!(analytic.distance(numerical) < 2e-9);
        }
    }
}

#[test]
fn unanchored_bundle_recovers_both_signs_and_pure_decentering() {
    for truth in [
        ground(-0.13, 0.008, -0.013),
        ground(0.14, -0.011, 0.006),
        ground(0., 0.007, 0.),
    ] {
        let mut tracks = measure(&cameras(), &points());
        warp(truth, &mut tracks);
        let mut guess = lens();
        guess.fov_y = 60f32.to_radians();
        let result = guess
            .calibrate(&tracks, LensFit::FocalRadialTangential)
            .unwrap();
        let estimate = result.lens;
        eprintln!(
            "unanchored {estimate:?} rms {:.6}, {}",
            result.rms, result.accepted
        );
        assert_eq!(result.accepted, 490);
        assert!(result.rms < 0.001);
        assert!((estimate.focal_px - truth.focal_px).abs() < 0.1);
        assert!((estimate.k1 - truth.k1).abs() < 0.0001);
        assert!((estimate.p1 - truth.p1).abs() < 0.00001);
        assert!((estimate.p2 - truth.p2).abs() < 0.00001);
    }
}

#[test]
fn noisy_shot_with_false_matches_benefits_from_joint_decentering() {
    let truth = ground(-0.14, 0.012, -0.017);
    let mut tracks = noisy();
    warp(truth, &mut tracks);
    let real = points();
    for k in [0, 2, 4, 6] {
        tracks[k].anchor = Some(real[k]);
    }
    let mut guess = lens();
    guess.fov_y = 58f32.to_radians();
    let model = guess
        .calibrate(&tracks, LensFit::FocalRadialTangential)
        .unwrap();
    let estimate = model.lens;
    let radial = guess.calibrate(&tracks, LensFit::FocalAndRadial).unwrap();
    eprintln!(
        "anchored {estimate:?} rms {:.6} vs {:.6}, {}",
        model.rms, radial.rms, model.accepted
    );
    // At least 20% less mean squared reprojection error, without gaining
    // apparent precision by discarding additional observations.
    assert!(model.rms.powi(2) < radial.rms.powi(2) * 0.8 && model.rms < 0.4);
    assert!(model.accepted >= radial.accepted);
    assert_eq!(model.accepted, 406);
    assert!((estimate.k1 - truth.k1).abs() < 0.04);
    for (error, sigma) in [
        (estimate.p1 - truth.p1, estimate.p1_sigma),
        (estimate.p2 - truth.p2, estimate.p2_sigma),
    ] {
        let sigma = sigma.unwrap();
        assert!(sigma > 0. && sigma < 0.003);
        assert!(error.abs() < 3. * sigma);
    }
    assert_eq!(radial.lens.p1_sigma, None);
    assert_eq!(radial.lens.p2_sigma, None);
    for (computed, reference) in model.cameras.iter().zip(cameras()) {
        assert!(computed.eye.distance(reference.eye) < 0.04);
    }
}

#[test]
fn invalid_coefficients_and_folds_fail_without_extrapolating() {
    for lens in [ground(0., f64::NAN, 0.), ground(0., 0., f64::INFINITY)] {
        assert!(lens.undistort(Vec2::ZERO).is_none());
        assert!(lens.distort(Vec2::ZERO).is_none());
        assert!(lens.rectification_map().is_err());
        assert!(lens.distortion_map().is_err());
    }
    // For p2 = 0.1 the leftmost monotonic point on the X axis is at
    // x = -1/(6*p2), mapping to -1/(12*p2) in normalized units.
    let lens = Calibration::new([400, 300], 100., 0.).with_tangential(0., 0.1);
    assert!(lens.distort(vec2(20., 150.)).is_none());
    assert!(lens.undistort(vec2(110., 150.)).is_none());
    let near_fold = vec2(35., 150.);
    let raw = lens.distort(near_fold).unwrap();
    assert!(lens.undistort(raw).unwrap().distance(near_fold) < 0.001);

    // A positive radial coefficient can create another increasing branch
    // beyond a fold. The far side must never be used for rendering.
    let lens = Calibration::new([400, 300], 10., 0.01).with_tangential(0., 0.1);
    assert!(lens.distort(vec2(5., 150.)).is_none());
    assert!(lens.distort(vec2(395., 150.)).is_some());
}

#[test]
fn wide_noisy_shot_recovers_tangential_distortion_without_a_survey() {
    let fov_y = 66f32.to_radians();
    let truth = Calibration::new(lens().size, 480. / (0.5 * fov_y as f64).tan(), -0.17)
        .with_tangential(-0.024, 0.018);
    let mut poses = cameras();
    for c in &mut poses {
        c.projection = Projection::Perspective { fov_y };
    }
    let points: Vec<_> = points()
        .into_iter()
        .map(|p| p * vec3(2.55, 2.6, 1.3))
        .collect();
    let mut tracks = measure(&poses, &points);
    warp(truth, &mut tracks);
    let mut seed = 95u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 16777216. - 0.5
    };
    for (j, t) in tracks.iter_mut().enumerate() {
        for (i, point) in t.pixels.iter_mut().enumerate() {
            let p = point.unwrap();
            *point = if (j * 3 + i) % 13 == 0
                || p.min_element() < 0.
                || !p.cmplt(vec2(1280., 960.)).all()
            {
                None
            } else if (i * 7 + j) % 17 == 0 {
                Some(p + vec2(-80., 42.))
            } else {
                Some(p + vec2(random(), random()))
            }
        }
    }
    let mut guess = lens();
    guess.fov_y = 50f32.to_radians();
    let result = guess
        .calibrate(&tracks, LensFit::FocalRadialTangential)
        .unwrap();
    let estimated = result.lens;
    eprintln!(
        "wide-noisy {estimated:?} accepted {}/{}, rms {}",
        result.accepted, result.observations, result.rms
    );
    assert!(result.accepted > 390 && result.rms < 0.5);
    assert!((estimated.k1 - truth.k1).abs() < 0.012);
    assert!((estimated.p1 - truth.p1).abs() < 0.003);
    assert!((estimated.p2 - truth.p2).abs() < 0.003);
    assert!((estimated.focal_px - truth.focal_px).abs() < 12.);
}

#[test]
fn parallel_unanchored_motion_cannot_separate_depth_from_lens_scale() {
    let mut poses = cameras();
    for (i, pose) in poses.iter_mut().enumerate() {
        pose.eye = vec3(0.12 * i as f32, 0., 3.);
        pose.target = pose.eye - Vec3::Z;
        pose.up = Vec3::Y;
    }
    let mut tracks = measure(&poses, &points());
    warp(ground(-0.1, 0.009, -0.011), &mut tracks);
    let result = lens().calibrate(&tracks, LensFit::FocalRadialTangential);
    eprintln!("parallel motion {:?}", result.as_ref().map(|r| r.lens));
    assert!(matches!(result, Err(ReconstructionError::Calibration)));
}

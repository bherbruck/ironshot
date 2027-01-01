use super::*;

fn quadrature(bsdf: &FiberBsdf) -> (f32, Vec3, Vec3) {
    let mut pdf = 0_f64;
    let mut energy = glam::DVec3::ZERO;
    let mut moment = glam::DVec3::ZERO;
    let area = 2. * TAU / (192. * 320.);
    for j in 0..192 {
        let s = 2. * (j as f32 + 0.5) / 192. - 1.;
        for i in 0..320 {
            let (x, z) = (TAU * (i as f32 + 0.5) / 320.).sin_cos();
            let direction = vec3(x * complement(s), s, z * complement(s));
            let response = bsdf.evaluate(direction);
            pdf += f64::from(response.pdf * area);
            energy += (response.value * area).as_dvec3();
            moment += (direction * response.pdf * area).as_dvec3();
        }
    }
    (pdf as f32, energy.as_vec3(), moment.as_vec3())
}

#[test]
fn quadrature_recovers_absorbed_energy_and_pdf() {
    for roughness in [0.18, 0.42, 0.85, 1.] {
        let bsdf = Fiber {
            longitudinal: roughness,
            azimuthal: 0.45,
            ..Fiber::default()
        }
        .scattering(Vec3::Y, vec3(0., -0.28, 1.), 0.46)
        .unwrap();
        let (pdf, energy, _) = quadrature(&bsdf);
        assert!((pdf - 1.).abs() < 0.001, "{roughness}, {pdf}");
        assert!(energy.abs_diff_eq(bsdf.albedo(), 0.001));
        assert!(energy.x > energy.y && energy.y > energy.z);
    }
}

#[test]
fn clear_cylinder_preserves_white_and_opaque_limit_matches_fresnel() {
    for h in [-1., -0.999, 0., 0.48, 1.] {
        for view in [Vec3::Y, Vec3::Z, vec3(0., 1., 0.002)] {
            let clear = Fiber {
                absorption: Vec3::ZERO,
                ..Default::default()
            };
            let bsdf = clear.scattering(Vec3::Y, view, h).unwrap();
            assert!(bsdf.albedo().abs_diff_eq(Vec3::ONE, 1e-5));
            for roughness in [0.02, 1.] {
                let fiber = Fiber {
                    longitudinal: roughness,
                    azimuthal: roughness,
                    ..clear
                };
                let kernel = fiber.scattering(Vec3::Y, view, h).unwrap();
                let sampled = kernel.sample(Vec4::splat(0.5)).unwrap();
                assert!(sampled.direction.is_normalized() && sampled.pdf.is_finite());
                assert!(sampled.weight.abs_diff_eq(Vec3::ONE, 1e-5));
            }
        }
    }
    let black = Fiber {
        absorption: Vec3::splat(100.),
        ior: 1.5,
        ..Default::default()
    };
    let bsdf = black.scattering(Vec3::Y, Vec3::Z, 0.).unwrap();
    assert!(bsdf.albedo().abs_diff_eq(Vec3::splat(0.04), 1e-6));
}

fn radical(mut i: u32, base: u32) -> f32 {
    let mut result = 0.;
    let mut step = 1.;
    while i > 0 {
        step /= base as f32;
        result += (i % base) as f32 * step;
        i /= base;
    }
    result
}

#[test]
fn importance_sampling_matches_evaluation_and_first_moment() {
    let model = Fiber::melanin(0.25, 0.6);
    let bsdf = model.scattering(Vec3::Y, vec3(0., 0.6, 1.), -0.35).unwrap();
    let (_, _, expected) = quadrature(&bsdf);
    let mut mean = Vec3::ZERO;
    let mut energy = Vec3::ZERO;
    let count = 16384;
    for i in 1..=count {
        let draw = Vec4::from_array([2, 3, 5, 7].map(|p| radical(i, p)));
        let sample = bsdf.sample(draw).unwrap();
        let response = bsdf.evaluate(sample.direction);
        assert!(sample.direction.is_normalized());
        assert_eq!(response.pdf, sample.pdf);
        assert_eq!(response.value / response.pdf, sample.weight);
        mean += sample.direction / count as f32;
        energy += sample.weight / count as f32;
    }
    assert!(mean.abs_diff_eq(expected, 0.003), "{mean:?}, {expected:?}");
    assert!(energy.abs_diff_eq(bsdf.albedo(), 0.003));
}

#[test]
fn impact_parameter_mirrors_the_lobes() {
    let fiber = Fiber::default();
    let left = fiber.scattering(Vec3::Y, Vec3::Z, -0.42).unwrap();
    let right = fiber.scattering(Vec3::Y, Vec3::Z, 0.42).unwrap();
    for x in [-0.8, -0.1, 0.5] {
        let a = left.evaluate(vec3(x, 0., complement(x)));
        let b = right.evaluate(vec3(-x, 0., complement(x)));
        assert!(a.value.abs_diff_eq(b.value, 1e-5));
    }
}

#[test]
fn pigment_dye_round_trip_and_density_match_the_bundle_fit() {
    let tint = vec3(0.81, 0.4, 0.03);
    for beta in [0.1, 0.3, 0.8, 1.] {
        let dyed = Fiber::pigment(0., 0., tint, beta).unwrap();
        assert!(dyed.bundle_color().abs_diff_eq(tint, 2e-6));
        let brown = Fiber::pigment(0.5, 0., Vec3::ONE, beta).unwrap();
        let expected = Fiber::melanin(std::f32::consts::LN_2, 0.);
        assert!(brown.absorption.abs_diff_eq(expected.absorption, 1e-6));
        let both = Fiber::pigment(0.5, 0., tint, beta).unwrap();
        assert!(
            both.absorption
                .abs_diff_eq(brown.absorption + dyed.absorption, 1e-6)
        );
    }
}

#[test]
fn invalid_parameters_and_degenerate_frames_are_rejected() {
    let fiber = Fiber::default();
    assert!(fiber.scattering(Vec3::ZERO, Vec3::Z, 0.).is_err());
    assert!(fiber.scattering(Vec3::Y, Vec3::Z, 1.1).is_err());
    assert!(
        !Fiber {
            longitudinal: 0.,
            ..fiber
        }
        .is_valid()
    );
    assert!(
        !Fiber {
            absorption: Vec3::NAN,
            ..fiber
        }
        .is_valid()
    );
    let bsdf = fiber.scattering(Vec3::Y, Vec3::Z, 0.).unwrap();
    assert!(bsdf.sample(Vec4::ONE).is_none());
}

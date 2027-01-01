use super::*;
use crate::{
    AlphaMode, Camera, DirectionalLight, Frame, Instance, Material, Mesh, PathTracer, Projection,
    Scene,
    shading::{AreaLight, PunctualLight},
    trace::passes::{LightGroups, LightPass, LightSource},
};
use glam::{Vec2, vec3};
use std::f32::consts::PI;

fn setup() -> (Scene, Camera) {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::ZERO;
    let camera = Camera {
        eye: 3. * Vec3::Z,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.0001 },
        ..Default::default()
    };
    (scene, camera)
}

fn slab(lo: f32, hi: f32, medium: VolumeMedium, emission: Vec3) -> VolumeGrid {
    VolumeGrid::from_fn(
        vec3(-2., -2., lo),
        vec3(2., 2., hi),
        [5, 3, 7],
        medium,
        |_| Voxel {
            density: 1.,
            emission,
        },
    )
    .unwrap()
}

fn plane(center: Vec3, extent: f32, material: Material) -> Instance {
    let corners =
        [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| center + extent * vec3(x, y, 0.));
    Instance::new(
        Mesh::new(corners.to_vec(), vec![[0, 1, 2], [0, 2, 3]]).unwrap(),
        material,
    )
}

fn render(shot: &PreparedScene<'_>, camera: &Camera) -> Vec3 {
    let mut film = Frame::new(1, 1).unwrap();
    let layers = shot.render_lighting(camera, &mut film, None).unwrap();
    let beauty = film.linear().unwrap()[0];
    assert!(layers.pixels()[0].beauty().abs_diff_eq(beauty, 0.0002));
    beauty
}

#[test]
fn exact_density_integrals_in_both_directions_and_on_boundaries() {
    let medium = VolumeMedium {
        absorption: vec3(0., 1., 2.),
        scattering: 0.5,
        ..Default::default()
    };
    let grid = VolumeGrid::from_fn(Vec3::ZERO, Vec3::ONE, [4, 4, 4], medium, |p| p.x * 2.).unwrap();
    let rate = medium.absorption + Vec3::splat(0.5);
    let corner = Vec3::splat(-0.5);
    let opposite = Vec3::splat(1.5);
    let expected = (-rate * 3_f32.sqrt()).exp();
    assert!(
        grid.transmittance(corner, opposite)
            .abs_diff_eq(expected, 1e-6)
    );
    assert!(
        grid.transmittance(opposite, corner)
            .abs_diff_eq(expected, 1e-6)
    );
    // Enter exactly at the centre cell face in the negative direction.
    assert!(
        grid.transmittance(Vec3::X * 0.5, Vec3::ZERO)
            .abs_diff_eq((-rate * 0.25).exp(), 1e-6)
    );
    assert_eq!(grid.transmittance(Vec3::Y, Vec3::Y + Vec3::X), Vec3::ONE);
    assert_eq!(grid.transmittance(Vec3::ONE, Vec3::ONE), Vec3::ONE);
}

#[test]
fn overlapping_fields_add_coefficients_and_emission_in_camera_order() {
    let (mut scene, camera) = setup();
    scene.lighting.background = Vec3::splat(0.5);
    let absorption = |a| VolumeMedium {
        absorption: Vec3::splat(a),
        ..Default::default()
    };
    let a = slab(0., 2., absorption(0.7), Vec3::X);
    let b = slab(-1., 1., absorption(1.3), Vec3::Y);
    let c = slab(-1., 2., absorption(0.), Vec3::Z);
    let integrate = |source: Vec3, extinction: f32, incoming: Vec3| {
        let t = (-extinction).exp();
        source * ((1. - t) / extinction) + t * incoming
    };
    let back = integrate(Vec3::Y + Vec3::Z, 1.3, scene.lighting.background);
    let mid = integrate(Vec3::ONE, 2., back);
    let expected = integrate(Vec3::X + Vec3::Z, 0.7, mid);
    for grids in [[&a, &b, &c], [&c, &b, &a]] {
        let mut shot = PathTracer {
            samples: 1,
            ..Default::default()
        }
        .prepare(&scene);
        for grid in grids {
            shot = shot.with_volume(grid.clone());
        }
        let mut film = Frame::new(1, 1).unwrap();
        let mut groups = LightGroups::default();
        groups.assign("Gas", LightSource::Environment).unwrap();
        groups.assign("Back", LightSource::Background).unwrap();
        let layers = shot
            .render_grouped(&camera, &mut film, None, &groups)
            .unwrap();
        let pixel = layers.pixels()[0];
        assert!(pixel.beauty().abs_diff_eq(expected, 2e-6));
        assert!(pixel[LightPass::Emission].abs_diff_eq(layers.group_pixel(0)[1], 1e-6));
        assert!(pixel[LightPass::Environment].abs_diff_eq(layers.group_pixel(0)[2], 1e-6));
        assert!(film.linear().unwrap()[0].abs_diff_eq(expected, 2e-6));
    }
}

#[test]
fn camera_clipping_and_partial_mesh_coverage_bound_the_visible_column() {
    let (mut scene, mut camera) = setup();
    camera.near = 1.;
    camera.far = 4.;
    let glow = slab(-3., 4., VolumeMedium::default(), Vec3::ONE);
    let tracer = PathTracer {
        samples: 1,
        ..Default::default()
    };
    assert!(
        render(&tracer.prepare(&scene).with_volume(glow.clone()), &camera)
            .abs_diff_eq(Vec3::splat(3.), 1e-5)
    );
    scene.push(plane(
        Vec3::ZERO,
        1.,
        Material {
            alpha_mode: AlphaMode::Blend,
            opacity: 0.25,
            ..Default::default()
        },
    ));
    // Two units before the panel and one behind, visible through 75%.
    let result = render(
        &PathTracer {
            bounces: 0,
            ..tracer
        }
        .prepare(&scene)
        .with_volume(glow),
        &camera,
    );
    assert!(result.abs_diff_eq(Vec3::splat(2.75), 1e-5));
}

#[test]
fn transparent_grid_has_correct_coverage_and_premultiplied_radiance() {
    let (mut scene, camera) = setup();
    scene.lighting.background = Vec3::splat(50.);
    let k = std::f32::consts::LN_2;
    let field = slab(
        0.,
        1.,
        VolumeMedium {
            absorption: Vec3::splat(k),
            ..Default::default()
        },
        Vec3::X * k,
    );
    let mut film = Frame::new(1, 1).unwrap();
    let shot = PathTracer::default()
        .prepare(&scene)
        .with_volume(field)
        .with_transparent_background();
    let layers = shot.render_lighting(&camera, &mut film, None).unwrap();
    assert_eq!(film.rgba()[3], 128);
    assert!(film.linear().unwrap()[0].abs_diff_eq(Vec3::X, 1e-6));
    assert!(layers.pixels()[0].beauty().abs_diff_eq(Vec3::X, 1e-6));
    assert!(film.pick(0, 0).is_none());
}

#[test]
fn phase_densities_normalize_and_sampling_matches_the_first_two_moments() {
    for (phase, mean, second) in [
        (Phase::Isotropic, 0., 1. / 3.),
        (Phase::Rayleigh, 0., 0.4),
        (
            Phase::HenyeyGreenstein(0.64),
            0.64,
            (1. + 2. * 0.64 * 0.64) / 3.,
        ),
        (
            Phase::HenyeyGreenstein(-0.43),
            -0.43,
            (1. + 2. * 0.43 * 0.43) / 3.,
        ),
    ] {
        let mut mass = 0_f64;
        let mut m1 = 0_f64;
        let mut m2 = 0_f64;
        for i in 0..8192 {
            let u = (i as f32 + 0.5) / 8192.;
            mass += f64::from(phase.pdf(2. * u - 1.) * 4. * PI) / 8192.;
            let dir = phase.sample(Vec3::Y, Vec2::new(u, (31. * u).fract()));
            assert!(dir.is_normalized());
            m1 += f64::from(dir.y) / 8192.;
            m2 += f64::from(dir.y * dir.y) / 8192.;
        }
        assert!((mass - 1.).abs() < 1e-5);
        assert!((m1 - mean).abs() < 1e-5);
        assert!((m2 - second).abs() < 1e-5);
    }
}

#[test]
fn overlapping_collision_rates_select_the_correct_phase_and_shadow_depth() {
    let (mut scene, camera) = setup();
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(Vec3::Z, Vec3::splat(4. * PI)));
    let a = VolumeMedium {
        absorption: Vec3::splat(0.2),
        scattering: 0.8,
        phase: Phase::Rayleigh,
    };
    let b = VolumeMedium {
        absorption: Vec3::splat(0.1),
        scattering: 0.3,
        phase: Phase::HenyeyGreenstein(0.3),
    };
    let tracer = PathTracer {
        samples: 16384,
        bounces: 0,
        seed: 3,
    };
    let shot = tracer
        .prepare(&scene)
        .with_volume(slab(0., 1., a, Vec3::ZERO))
        .with_volume(slab(0., 1., b, Vec3::ZERO));
    let mut film = Frame::new(1, 1).unwrap();
    let mut groups = LightGroups::default();
    groups.assign("Sun", LightSource::Directional(0)).unwrap();
    let layers = shot
        .render_grouped(&camera, &mut film, None, &groups)
        .unwrap();
    let source = 4. * PI * (a.scattering * a.phase.pdf(-1.) + b.scattering * b.phase.pdf(-1.));
    let expected = source * (1. - (-2.8_f32).exp()) / 2.8;
    let volume = layers.pixels()[0][LightPass::VolumeDirect];
    assert!(
        volume.abs_diff_eq(Vec3::splat(expected), 0.009),
        "{volume:?} vs {expected}"
    );
    assert_eq!(volume, layers.group_pixel(0)[1]);
}

#[test]
fn surface_shadows_attenuate_mesh_area_and_point_lights_only_up_to_the_light() {
    let (mut scene, camera) = setup();
    scene.push(plane(Vec3::ZERO, 1., Material::default()));
    let center = vec3(1., 0., 1.);
    scene
        .lighting
        .punctual
        .push(PunctualLight::point(center, Vec3::X * 5.));
    scene.lighting.areas.push(AreaLight::new(
        center,
        0.04 * Vec3::X,
        -0.04 * Vec3::Y,
        Vec3::Y * 4000.,
    ));
    scene.push(plane(
        center,
        0.02,
        Material {
            emission: Vec3::Z * 4000.,
            ..Default::default()
        },
    ));
    let tracer = PathTracer {
        samples: 1024,
        bounces: 0,
        seed: 18,
    };
    // An offset mesh emitter keeps its neighbours from sitting on a blocker.
    scene.instances[1].transform = glam::Mat4::from_translation(0.08 * Vec3::Y);
    let clear = render(&tracer.prepare(&scene), &camera);
    assert!(clear.min_element() > 0.1);
    let block = VolumeGrid::from_fn(
        vec3(0.5, -1., 0.),
        vec3(8., 1., 8.),
        [6, 4, 3],
        VolumeMedium {
            absorption: Vec3::splat(1.),
            ..Default::default()
        },
        |_| 1.,
    )
    .unwrap();
    let cloudy = render(&tracer.prepare(&scene).with_volume(block), &camera);
    assert!(
        (cloudy / clear).abs_diff_eq(Vec3::splat((-0.5_f32.sqrt()).exp()), 0.004),
        "{cloudy:?} vs {clear:?}"
    );
}

#[test]
fn one_sample_resolves_thin_haze_and_its_ballistic_background() {
    let (mut scene, camera) = setup();
    scene.lighting.background = Vec3::Y;
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(Vec3::Z, Vec3::X * 4. * PI));
    let fog = slab(
        0.,
        1.,
        VolumeMedium {
            scattering: 1e-5,
            ..Default::default()
        },
        Vec3::Z,
    );
    let shot = PathTracer {
        samples: 1,
        bounces: 0,
        seed: 13,
    }
    .prepare(&scene)
    .with_volume(fog);
    let c = render(&shot, &camera);
    assert!((c.x - 1e-5).abs() < 1e-9, "{c:?}");
    assert_eq!(c.y, (-1e-5_f32).exp());
    assert!((c.z - 0.999995).abs() < 1e-6);
}

#[test]
fn hdri_multiple_scattering_conserves_energy_and_progressive_samples() {
    let (mut scene, camera) = setup();
    scene.lighting.background = Vec3::ONE;
    scene.lighting.hdri = Some(Arc::new(
        crate::shading::Hdri::new(8, 4, vec![Vec3::ONE; 32]).unwrap(),
    ));
    let fog = slab(
        0.,
        1.,
        VolumeMedium {
            scattering: 0.65,
            phase: Phase::Rayleigh,
            ..Default::default()
        },
        Vec3::ZERO,
    );
    let shot = PathTracer {
        samples: 4096,
        bounces: 12,
        seed: 9,
    }
    .prepare(&scene)
    .with_volume(fog);
    let mut film = Frame::new(1, 1).unwrap();
    let layers = shot.render_lighting(&camera, &mut film, None).unwrap();
    let pixel = layers.pixels()[0];
    let value = film.linear().unwrap()[0];
    assert!(value.abs_diff_eq(Vec3::ONE, 0.02), "{value:?}");
    assert!(pixel[LightPass::VolumeIndirect].min_element() > 0.05);
    assert!(pixel.beauty().abs_diff_eq(value, 1e-4));
    let mut progressive = shot.progressive(&camera, &film);
    progressive.advance(&mut film, 262);
    progressive.advance(&mut film, 3834);
    assert_eq!(value, film.linear().unwrap()[0]);
}

#[test]
fn finite_sources_match_single_scattering_quadrature() {
    let (scene, camera) = setup();
    let medium = VolumeMedium {
        scattering: 0.75,
        absorption: vec3(0., 0.5, 1.),
        phase: Phase::HenyeyGreenstein(0.4),
    };
    let fog = slab(1., 2., medium, Vec3::ZERO);
    let origin = 3.5 * Vec3::Z;
    let mut scenes = [scene.clone(), scene.clone(), scene.clone(), scene];
    let mut spot = PunctualLight::point(origin, Vec3::ONE);
    spot.spot = Some(crate::shading::Spot {
        direction: -Vec3::Z,
        inner: 0.1,
        outer: 0.2,
    });
    scenes[0].lighting.punctual.push(spot);
    scenes[1].lighting.areas.push(AreaLight::new(
        origin,
        0.01 * Vec3::X,
        -0.01 * Vec3::Y,
        Vec3::splat(1e4),
    ));
    scenes[2].push(plane(
        origin,
        0.005,
        Material {
            emission: Vec3::splat(1e4),
            ..Default::default()
        },
    ));
    let mut disk =
        AreaLight::ellipse(origin, 0.001 * Vec3::X, -0.002 * Vec3::Y, Vec3::ONE).with_spread(1.2);
    disk.radiance = Vec3::splat((disk.area() * disk.spread_gain(1.)).recip());
    scenes[3].lighting.areas.push(disk);

    // Each emitter has unit on-axis intensity in the point limit. The
    // shadow and camera legs both traverse the same distance in the fog.
    let mut expected = Vec3::ZERO;
    let extinction = medium.absorption + Vec3::splat(medium.scattering);
    for i in 0..2048 {
        let t = (i as f32 + 0.5) / 2048.;
        expected += (-2. * t * extinction).exp() / (1.5 + t).powi(2);
    }
    expected *= medium.phase.pdf(-1.) * medium.scattering / 2048.;
    let tracer = PathTracer {
        samples: 1024,
        bounces: 0,
        seed: 12,
    };
    for scene in scenes {
        let shot = tracer.prepare(&scene).with_volume(fog.clone());
        let value = render(&shot, &camera);
        assert!(
            (value / expected).abs_diff_eq(Vec3::ONE, 0.004),
            "{value:?} vs {expected:?}"
        );
    }
}

#[test]
fn off_axis_beam_is_dark_for_explicit_and_phase_sampled_volume_paths() {
    let (mut scene, camera) = setup();
    let fog = VolumeGrid::from_fn(
        vec3(-0.1, -0.1, 1.9),
        vec3(0.1, 0.1, 2.),
        [2; 3],
        VolumeMedium {
            scattering: 1.,
            phase: Phase::HenyeyGreenstein(0.45),
            ..Default::default()
        },
        |_| 1.,
    )
    .unwrap();
    // Every possible collision is at least 0.4 units to the left of the
    // disk. Even the nearest edge lies outside a 0.2-radian half spread.
    let disk = AreaLight::ellipse(
        vec3(1.5, 0., 1.),
        2. * Vec3::X,
        2. * Vec3::Y,
        Vec3::splat(20.),
    );
    scene.lighting.areas.push(disk);
    let mut tracer = PathTracer {
        samples: 1024,
        bounces: 1,
        seed: 18,
    };
    let lit = render(&tracer.prepare(&scene).with_volume(fog.clone()), &camera);
    assert!(lit.min_element() > 0.01, "{lit:?}");
    scene.lighting.areas[0] = disk.with_spread(0.4);
    for bounces in 0..=1 {
        tracer.bounces = bounces;
        let dark = render(&tracer.prepare(&scene).with_volume(fog.clone()), &camera);
        assert_eq!(dark, Vec3::ZERO);
    }
}

#[test]
fn blockers_cast_shadows_on_in_scattered_light() {
    let (mut scene, camera) = setup();
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(Vec3::X, Vec3::ONE * 4. * PI));
    let fog = slab(
        0.,
        1.,
        VolumeMedium {
            scattering: 0.2,
            ..Default::default()
        },
        Vec3::ZERO,
    );
    let tracer = PathTracer {
        samples: 1,
        bounces: 0,
        seed: 0,
    };
    let lit = render(&tracer.prepare(&scene).with_volume(fog.clone()), &camera);
    assert!(lit.min_element() > 0.1);
    let mut panel = plane(Vec3::ZERO, 2., Material::default());
    panel.transform = glam::Mat4::from_translation(Vec3::X) * glam::Mat4::from_rotation_y(PI / 2.);
    scene.push(panel);
    assert_eq!(
        render(&tracer.prepare(&scene).with_volume(fog), &camera),
        Vec3::ZERO
    );
}

#[test]
fn validation_checks_dimensions_samples_and_coefficients() {
    let create = |cells, medium, data| {
        VolumeGrid::new(Vec3::ZERO, Vec3::ONE, cells, medium, data).unwrap_err()
    };
    assert_eq!(
        create([0, 1, 1], VolumeMedium::default(), vec![]),
        VolumeError::Domain
    );
    assert_eq!(
        create([u32::MAX; 3], VolumeMedium::default(), vec![]),
        VolumeError::Domain
    );
    assert_eq!(
        create([1; 3], VolumeMedium::default(), vec![]),
        VolumeError::Count
    );
    assert_eq!(
        create([1; 3], VolumeMedium::default(), vec![Voxel::from(f32::NAN)]),
        VolumeError::Voxel(0)
    );
    assert_eq!(
        create(
            [1; 3],
            VolumeMedium {
                phase: Phase::HenyeyGreenstein(1.),
                ..Default::default()
            },
            vec![Voxel::default()]
        ),
        VolumeError::Medium
    );
}

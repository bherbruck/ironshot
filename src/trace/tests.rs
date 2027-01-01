use super::*;
use crate::{DirectionalLight, Instance, Material, Mesh, Projection};
use glam::Mat4;
use rayon::ThreadPoolBuilder;

fn plane(scale: f32, z: f32) -> Instance {
    let points = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(x, y)| Vec3::new(x * scale, y * scale, z));
    let mesh = Mesh::new(points.to_vec(), vec![[0, 1, 2], [0, 2, 3]]).unwrap();
    Instance::new(mesh, Material::default())
}

fn camera() -> Camera {
    Camera {
        eye: Vec3::Z * 3.0,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 2.0 },
        near: 0.1,
        far: 10.0,
        ..Default::default()
    }
}

fn dark() -> Scene {
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.lights.clear();
    scene
}

#[test]
fn shadow_blocker_only_affects_lighting() {
    let mut scene = dark();
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(Vec3::new(1.0, 0.0, 1.0), Vec3::ONE));
    let id = scene.push(plane(1.0, 0.0));
    let mut tracer = PathTracer {
        samples: 1,
        bounces: 0,
        seed: 0,
    };
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    tracer.render(&scene, &camera(), &mut frame);
    assert!(frame.linear[0].x > 0.0);
    let z = frame.depth[0];
    scene.push(plane(0.5, 1.0).with_transform(Mat4::from_translation(Vec3::X)));
    tracer.render(&scene, &camera(), &mut frame);
    assert_eq!(frame.linear[0], Vec3::ZERO);
    assert_eq!(frame.depth[0], z);
    assert_eq!(frame.ids, [id]);
}

#[test]
fn one_bounce_reaches_emitter_behind_camera() {
    let mut scene = dark();
    scene.push(plane(1.0, 0.0));
    let mut emitter = plane(100.0, 4.0);
    emitter.material.emission = Vec3::X;
    scene.push(emitter);
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    let mut tracer = PathTracer {
        samples: 32,
        bounces: 0,
        seed: 0,
    };
    tracer.render(&scene, &camera(), &mut frame);
    assert_eq!(frame.linear[0], Vec3::ZERO);
    tracer.bounces = 1;
    tracer.render(&scene, &camera(), &mut frame);
    assert!(frame.linear[0].x > 0.0);
    assert_eq!(frame.linear[0].y, 0.0);
}

#[test]
fn bvh_finds_nearest_visible_in_clip_range() {
    let mut scene = Scene::default();
    for i in 0..20 {
        scene.push(plane(1.0, -(i as f32) * 0.25));
    }
    scene.push(plane(1.0, 2.95));
    scene.instances[0].visible = false;
    let mut frame = Frame::new(1, 1).unwrap();
    PathTracer::default().render(&scene, &camera(), &mut frame);
    let pick = frame.pick(0, 0).unwrap();
    assert_eq!(pick.id, scene.instances[1].id);
    assert!((pick.depth - (3.25 - 0.1) / 9.9).abs() < 1e-5);
    PathTracer::default().render(&Scene::default(), &camera(), &mut frame);
    assert!(frame.pick(0, 0).is_none() && frame.depth[0].is_infinite());
}

#[test]
fn worker_schedule_does_not_change_pixels() {
    let mut scene = Scene::default();
    scene.push(plane(0.79, 0.0));
    let prepared = PathTracer::default().prepare(&scene);
    let render = |workers| {
        let mut frame = Frame::new(15, 11).unwrap();
        let pool = ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        pool.install(|| prepared.render(&camera(), &mut frame));
        frame
    };
    let a = render(1);
    let b = render(3);
    assert_eq!(a.rgba, b.rgba);
    assert_eq!(a.ids, b.ids);
    assert_eq!(a.depth, b.depth);
}

#[test]
fn adaptive_stops_flat_background_and_respects_budget() {
    let scene = dark();
    let tracer = PathTracer {
        samples: 32,
        ..Default::default()
    };
    let mut frame = Frame::new(6, 7).unwrap();
    let adaptive = AdaptiveSampling {
        min_samples: 5,
        ..Default::default()
    };
    assert_eq!(
        tracer.render_adaptive(&scene, &camera(), &mut frame, adaptive),
        6 * 7 * 5
    );
    let tiny = PathTracer {
        samples: 2,
        ..tracer
    };
    assert_eq!(
        tiny.render_adaptive(&scene, &camera(), &mut frame, adaptive),
        6 * 7 * 2
    );
}

#[test]
fn progressive_batches_equal_one_exposure_bit_for_bit() {
    let mut scene = Scene::default();
    scene.push(plane(0.67, 0.0));
    let tracer = PathTracer {
        samples: 13,
        ..Default::default()
    };
    let prepared = tracer.prepare(&scene);
    let mut whole = Frame::new(11, 8).unwrap();
    whole.enable_linear();
    let mut split = whole.clone();
    let mut view = prepared.progressive(&camera(), &split);
    assert_eq!(view.advance(&mut split, 1), 1);
    assert_eq!(view.advance(&mut split, 5), 6);
    assert_eq!(view.advance(&mut split, u32::MAX), 13);
    prepared.render(&camera(), &mut whole);
    assert_eq!(whole.linear, split.linear);
    assert_eq!(whole.rgba, split.rgba);
    assert_eq!(whole.faces, split.faces);
    assert_eq!(whole.ids, split.ids);
}

fn sample_center(scene: &Scene, samples: u32, bounces: u32) -> Vec3 {
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    let mut cam = camera();
    cam.projection = Projection::Orthographic { height: 0.001 };
    PathTracer {
        samples,
        bounces,
        seed: 42,
    }
    .render(scene, &cam, &mut frame);
    frame.linear[0]
}

#[test]
fn glass_attenuates_by_distance_and_not_interface_count() {
    let mut scene = dark();
    scene.lighting.ambient = Vec3::ONE;
    let glass = Material {
        base_ior: 1.0,
        roughness: 0.0,
        transmission: 1.0,
        absorption: Vec3::new(0.0, 1.0, 2.0),
        ..Default::default()
    };
    let slab = crate::geometry::cuboid(Vec3::new(4.0, 4.0, 1.25)).unwrap();
    scene.push(Instance::new(slab, glass));
    let result = sample_center(&scene, 1, 2);
    assert!(
        result.abs_diff_eq(glass.transmittance(1.25), 1e-5),
        "{result:?}"
    );
}

#[test]
fn uniform_environment_mis_preserves_white_furnace() {
    use crate::shading::Hdri;
    let mut scene = dark();
    let mut target = plane(2.0, 0.0);
    target.material = Material {
        albedo: Vec3::ONE,
        base_ior: 1.0,
        ..Default::default()
    };
    scene.push(target);
    scene.lighting.hdri = Some(Hdri::new(4, 2, vec![Vec3::ONE; 8]).unwrap().into());
    let radiance = sample_center(&scene, 1024, 1);
    assert!(radiance.abs_diff_eq(Vec3::ONE, 0.025), "{radiance:?}");
}

#[test]
fn area_light_mis_agrees_with_direct_integration_and_respects_visibility() {
    use crate::shading::AreaLight;
    let mut scene = dark();
    scene.push(plane(1.0, 0.0));
    // This panel subtends a large enough angle for reflections to find
    // it often. Omitting the MIS weights would count its energy twice.
    scene.lighting.areas.push(AreaLight::new(
        Vec3::Z * 4.0,
        Vec3::X * 5.0,
        -Vec3::Y * 5.0,
        Vec3::ONE,
    ));
    let direct = sample_center(&scene, 1024, 0);
    let combined = sample_center(&scene, 1024, 1);
    assert!(
        direct.x > 0.05 && direct.abs_diff_eq(combined, 0.008),
        "{direct:?} {combined:?}"
    );
    scene.push(plane(6.0, 3.5));
    assert_eq!(sample_center(&scene, 16, 0), Vec3::ZERO);
}

#[test]
fn brushed_vndf_sampling_follows_grain() {
    let mut ratio = 0.0;
    let mat = Material {
        anisotropy: 0.95,
        tangent: Vec3::X,
        roughness: 0.25,
        ..Material::steel()
    };
    for i in 0..256 {
        if let Some((dir, weight, pdf)) =
            sampling::scatter(&mat, Vec3::Z, Vec3::Z, Sample::new(0, 12, i), 8)
        {
            assert!(weight.is_finite() && pdf > 0.0);
            ratio += dir.x.abs() - dir.y.abs();
        }
    }
    assert!(ratio > 10.0, "{ratio}");
}

#[test]
fn cloudy_solid_ballistic_and_scattered_light_balance() {
    let mut scene = dark();
    scene.lighting.ambient = Vec3::ONE;
    let resin = Material {
        base_ior: 1.0,
        roughness: 0.0,
        transmission: 1.0,
        scattering: 0.7,
        phase_g: 0.45,
        ..Default::default()
    };
    let block = crate::geometry::cuboid(Vec3::ONE).unwrap();
    scene.push(Instance::new(block, resin));
    // With two events only rays passing through both faces unscattered
    // can escape. More events restore energy in this unabsorbing medium.
    let direct = sample_center(&scene, 1024, 2);
    assert!((direct.x - (-0.7_f32).exp()).abs() < 0.01, "{direct:?}");
    let scattered = sample_center(&scene, 1024, 16);
    assert!((scattered.x - 1.0).abs() < 0.04, "{scattered:?}");
}

#[test]
fn nested_solids_replace_enclosing_medium_until_exit() {
    let mut scene = dark();
    scene.lighting.ambient = Vec3::ONE;
    let glass = Material {
        base_ior: 1.0,
        roughness: 0.0,
        transmission: 1.0,
        absorption: Vec3::X,
        ..Default::default()
    };
    scene.push(Instance::new(
        crate::geometry::cuboid(Vec3::splat(2.0)).unwrap(),
        glass,
    ));
    scene.push(Instance::new(
        crate::geometry::cuboid(Vec3::ONE).unwrap(),
        Material {
            absorption: Vec3::Y,
            ..glass
        },
    ));
    // Each material occupies one unit in Z. Russian roulette makes
    // the estimate noisy, but it must retain equal red and green energy.
    let result = sample_center(&scene, 1024, 4);
    let expected = Vec3::new((-1.0_f32).exp(), (-1.0_f32).exp(), 1.0);
    assert!(result.abs_diff_eq(expected, 0.02), "{result:?}");
}

#[test]
fn camera_inside_transmissive_shell_integrates_initial_segment() {
    let mut scene = dark();
    scene.lighting.ambient = Vec3::ONE;
    let glass = Material {
        base_ior: 1.0,
        roughness: 0.0,
        transmission: 1.0,
        absorption: Vec3::Y,
        ..Default::default()
    };
    scene.push(Instance::new(
        crate::geometry::cuboid(Vec3::splat(8.0)).unwrap(),
        glass,
    ));
    let result = sample_center(&scene, 1, 1);
    assert!(
        result.abs_diff_eq(glass.transmittance(7.0), 1e-6),
        "{result:?}"
    );
}

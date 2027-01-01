use super::*;
use crate::{DirectionalLight, Projection, shading::AreaLight, trace::Guiding};

const GUIDE: Guiding = Guiding {
    paths: 16_384,
    cell_size: 1.,
    strength: 0.8,
};

fn receiver() -> (Scene, Camera) {
    let (mut scene, mut camera) = panel_scene();
    // Exercise signed cell coordinates. All camera rays cover essentially
    // the same point, so pixel variance measures sampling noise.
    let center = Vec3::new(-2., 1., 0.);
    camera.eye += center;
    camera.target = center;
    camera.projection = Projection::Orthographic { height: 0.001 };
    scene.instances[0].transform = Mat4::from_translation(center);
    scene.instances[0].material = Material {
        albedo: Vec3::ONE,
        roughness: 1.,
        base_ior: 1.,
        ..Material::default()
    };
    (scene, camera)
}

fn moments(frame: &Frame) -> (f32, f32) {
    let pixels = frame.linear().unwrap();
    assert!(
        pixels
            .iter()
            .all(|p| p.is_finite() && p.min_element() >= 0.)
    );
    let mean = pixels.iter().map(|p| p.x).sum::<f32>() / pixels.len() as f32;
    let variance = pixels.iter().map(|p| (p.x - mean).powi(2)).sum::<f32>() / pixels.len() as f32;
    (mean, variance)
}

#[test]
#[ignore = "requires a GPU"]
fn indirect_guiding_reduces_noise_and_restarts_progressive_sampling() {
    let (mut scene, camera) = receiver();
    // The directional light hits the back of the receiver. Only paths that
    // bounce toward the small, non-emissive relay can contribute radiance.
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(-Vec3::Z, Vec3::splat(100.)));
    let panel = &scene.instances[0];
    let relay = Instance::new(panel.mesh.clone(), panel.material).with_transform(
        Mat4::from_translation(camera.target + Vec3::new(1.7, 0., 4.))
            * Mat4::from_scale(Vec3::splat(0.45)),
    );
    scene.push(relay);
    let mut tracer = GpuPathTracer::headless(64, 1).unwrap();
    tracer.seed = 52;
    assert!(tracer.guiding.is_none());
    let mut frame = Frame::new(40, 32).unwrap();
    frame.enable_linear();
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.guiding_cells(), 0);
    let ordinary = frame.clone();
    let (baseline, noise) = moments(&ordinary);
    assert!(
        baseline > 0.1 && noise > 0.,
        "mean {baseline}, variance {noise}"
    );

    tracer.guiding = Some(GUIDE);
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 64);
    assert_eq!(tracer.guiding_cells(), 1);
    assert_eq!(frame.ids(), ordinary.ids());
    assert_eq!(frame.depth(), ordinary.depth());
    let guided = frame.clone();
    let (mean, variance) = moments(&guided);
    eprintln!("Indirect mean {baseline} -> {mean}, variance {noise} -> {variance}");
    assert!(
        (mean / baseline - 1.).abs() < 0.15,
        "guided {mean}, ordinary {baseline}"
    );
    assert!(
        variance < noise * 0.35,
        "guided variance {variance}, ordinary {noise}"
    );

    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 128);
    tracer.guiding = Some(Guiding {
        strength: 0.4,
        ..GUIDE
    });
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 64);
    assert_ne!(frame.linear(), guided.linear());

    tracer.guiding = None;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 64);
    assert_eq!(tracer.guiding_cells(), 0);
    assert_eq!(frame.linear(), ordinary.linear());
    tracer.guiding = Some(GUIDE);
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(frame.linear(), guided.linear());
    let passes = tracer
        .render_lighting(&scene, &camera, &mut frame, None)
        .unwrap();
    for (light, &rgb) in passes.pixels().iter().zip(frame.linear().unwrap()) {
        assert!(light.beauty().abs_diff_eq(rgb, 1e-4));
    }
    assert_eq!(tracer.accumulated_samples(), 64);
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 128);
    tracer.guiding = Some(Guiding {
        cell_size: f32::NAN,
        ..GUIDE
    });
    assert!(
        tracer
            .render_progressive(&scene, &camera, &mut frame)
            .is_err()
    );
    tracer.guiding = Some(GUIDE);
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(frame.linear(), guided.linear());
}

#[test]
#[ignore = "requires a GPU"]
fn guided_light_sampling_preserves_energy_and_empty_guides_fall_back() {
    let (mut scene, camera) = receiver();
    scene.lighting.areas.push(AreaLight::new(
        camera.target + 4. * Vec3::Z,
        6. * Vec3::X,
        -6. * Vec3::Y,
        Vec3::ONE,
    ));
    let mut tracer = GpuPathTracer::headless(64, 1).unwrap();
    let mut frame = Frame::new(32, 24).unwrap();
    frame.enable_linear();
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let ordinary = frame.clone();
    tracer.guiding = Some(GUIDE);
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert_eq!(tracer.guiding_cells(), 1);
    // Projected solid angle of a square with half-width 3 at distance 4.
    // Both the direct and continuation proposals must use the mixed PDF.
    let ratio = 3_f32 / 5.;
    let expected = 4. * ratio * ratio.atan() / std::f32::consts::PI;
    for image in [&ordinary, &frame] {
        let (mean, _) = moments(image);
        assert!(
            (mean - expected).abs() < 0.012,
            "{mean} expected {expected}"
        );
    }

    // Zero paths disables training. A single path cannot populate a cell.
    // Neither case should consume an extra random dimension during tracing.
    for paths in [0, 1] {
        tracer.guiding = Some(Guiding { paths, ..GUIDE });
        tracer.render_frame(&scene, &camera, &mut frame).unwrap();
        assert_eq!(tracer.guiding_cells(), 0);
        assert_eq!(frame.linear(), ordinary.linear());
    }
    tracer.guiding = Some(GUIDE);
    tracer.bounces = 0;
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert_eq!(tracer.guiding_cells(), 0);
    assert!((moments(&frame).0 - expected).abs() < 0.012);
}

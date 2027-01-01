//! Compare rendered radiance before tone mapping. The analytic probe uses
//! a translated receiver so shading at the world origin cannot pass.
use ironshot::{
    Camera, Frame, Instance, Material, PathTracer, Projection, Rasterizer, Scene, geometry,
    glam::{Mat4, Vec3, vec3},
    shading::{PunctualLight, Spot},
    trace::Bvh,
};

const SAMPLES: u32 = 32;
const CENTER: Vec3 = Vec3::new(0.7, -0.4, 0.);

fn receiver(height: f32) -> (Scene, Camera) {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::ZERO;
    let material = Material {
        albedo: vec3(0.72, 0.88, 0.94),
        roughness: 0.8,
        ..Material::default()
    };
    scene.push(
        Instance::new(geometry::cuboid(vec3(10., 10., 0.2)).unwrap(), material)
            .with_transform(Mat4::from_translation(-0.1 * Vec3::Z)),
    );
    let camera = Camera {
        eye: CENTER + Vec3::Z * 4.,
        target: CENTER,
        projection: Projection::Orthographic { height },
        ..Camera::default()
    };
    (scene, camera)
}

fn output(w: u32, h: u32) -> Frame {
    let mut frame = Frame::new(w, h).unwrap();
    frame.enable_linear();
    frame
}

fn check(label: &str, frame: &Frame, expected: Vec3) {
    let actual = frame.linear().unwrap()[frame.ids().len() / 2];
    let tolerance = if expected == Vec3::ZERO { 0. } else { 0.001 };
    assert!(
        actual.abs_diff_eq(expected, tolerance),
        "{label}: {actual} expected {expected}"
    );
}

// Every step changes one aspect of the scene. The two expected values
// differ only in the presence of an occluder, since preview has no shadows.
fn probes(mut visit: impl FnMut(&str, &Scene, &Camera, Vec3, Vec3)) {
    let (mut scene, camera) = receiver(0.008);
    let direction = vec3(0.6, 0., 0.8);
    let intensity = vec3(12., 7., 3.);
    let mut lamp = PunctualLight::point(CENTER + direction * 2., intensity);
    let material = scene.instances[0].material;
    let full = material.brdf(Vec3::Z, Vec3::Z, direction) * intensity * (0.8 / 4.);
    let mut illuminate = |name, light, factor: f32| {
        scene.lighting.punctual = vec![light];
        visit(name, &scene, &camera, full * factor, full * factor);
    };
    illuminate("point", lamp, 1.);
    lamp.position = CENTER + direction * 4.;
    illuminate("double distance", lamp, 0.25);
    lamp.range = Some(8.);
    illuminate("half range", lamp, 0.25 * 15. / 16.);
    lamp.range = Some(3.95);
    illuminate("beyond range", lamp, 0.);
    lamp.position = CENTER + direction * 2.;
    lamp.range = None;
    lamp.spot = Some(Spot {
        direction: -direction,
        inner: 0.,
        outer: std::f32::consts::FRAC_PI_3,
    });
    illuminate("spot axis", lamp, 1.);
    // Cosine 0.75 is halfway between cos(0) and cos(60 degrees).
    lamp.spot.as_mut().unwrap().direction = -0.75 * direction + 7_f32.sqrt() * 0.25 * Vec3::Y;
    illuminate("penumbra", lamp, 0.25);
    lamp.spot.as_mut().unwrap().direction = direction;
    illuminate("reversed spot", lamp, 0.);
    lamp.spot.as_mut().unwrap().direction = -direction;
    illuminate("reoriented", lamp, 1.);
    lamp.intensity *= 0.5;
    illuminate("dimmer", lamp, 0.5);
    let blocker = geometry::cuboid(Vec3::splat(0.09)).unwrap();
    let offset = |distance| Mat4::from_translation(CENTER + direction * distance);
    scene.push(Instance::new(blocker, Material::default()).with_transform(offset(2.15)));
    visit("behind lamp", &scene, &camera, full * 0.5, full * 0.5);
    scene.instances[1].transform = offset(1.85);
    visit("in front of lamp", &scene, &camera, full * 0.5, Vec3::ZERO);
    scene.lighting.punctual.clear();
    visit("removed", &scene, &camera, Vec3::ZERO, Vec3::ZERO);
}

#[test]
fn cpu_renderers_match_analytic_falloff_and_finite_visibility() {
    let mut frame = output(9, 9);
    let mut raster = Rasterizer::default();
    let trace = PathTracer {
        samples: SAMPLES,
        bounces: 0,
        seed: 0,
    };
    let mut cache = Bvh::new(&Scene::default());
    probes(|label, scene, camera, open, visible| {
        scene.validate().unwrap();
        raster.render(scene, camera, &mut frame);
        check(label, &frame, open);
        trace
            .prepare_cached(scene, &mut cache)
            .render(camera, &mut frame);
        check(label, &frame, visible);
    });
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[test]
#[ignore = "requires a GPU"]
fn gpu_falloff_visibility_history_and_cpu_agreement() {
    use ironshot::{
        Renderer,
        gpu::{GpuRenderer, trace::GpuPathTracer},
    };
    let mut tracer = GpuPathTracer::headless(SAMPLES, 0).unwrap();
    let mut preview =
        GpuRenderer::from_device(tracer.device().clone(), tracer.queue().clone()).unwrap();
    let mut frame = output(9, 9);
    probes(|label, scene, camera, open, visible| {
        preview.render_frame(scene, camera, &mut frame).unwrap();
        check(label, &frame, open);
        for total in [SAMPLES, 2 * SAMPLES] {
            tracer
                .render_progressive(scene, camera, &mut frame)
                .unwrap();
            assert_eq!(tracer.accumulated_samples(), total, "history at {label}");
            check(label, &frame, visible);
        }
    });

    // Pixel-wise comparison over a whole pair of overlapping light pools,
    // including the range boundary, cone axis and penumbra.
    let (mut scene, camera) = receiver(3.6);
    let mut point = PunctualLight::point(CENTER + vec3(-1., 0.3, 1.4), vec3(4., 2., 1.));
    point.range = Some(2.1);
    let mut spot = PunctualLight::point(CENTER + vec3(1.2, 0., 1.6), vec3(1., 5., 8.));
    spot.spot = Some(Spot {
        direction: vec3(-0.4, -0.3, -1.).normalize(),
        inner: 0.23,
        outer: 0.68,
    });
    scene.lighting.punctual = vec![point, spot];
    let mut cpu = output(65, 41);
    let mut gpu = cpu.clone();
    let compare = |name: &str, cpu: &Frame, gpu: &Frame, tolerance: f32| {
        let a = cpu.linear().unwrap();
        let b = gpu.linear().unwrap();
        let mae = a
            .iter()
            .zip(b)
            .map(|(p, q)| (*p - *q).abs().element_sum())
            .sum::<f32>()
            / (3 * a.len()) as f32;
        eprintln!("{name} linear RGB MAE {mae:.7}");
        assert!(mae < tolerance);
    };
    Rasterizer::default().render(&scene, &camera, &mut cpu);
    preview.render_frame(&scene, &camera, &mut gpu).unwrap();
    compare("Preview", &cpu, &gpu, 0.0002);
    PathTracer {
        samples: SAMPLES,
        bounces: 0,
        seed: 0,
    }
    .render(&scene, &camera, &mut cpu);
    tracer.render_frame(&scene, &camera, &mut gpu).unwrap();
    compare("Trace", &cpu, &gpu, 0.001);
}

use super::*;
use crate::{DirectionalLight, Frame, Instance, Mesh, PathTracer, Scene, shading::AreaLight};
use glam::vec3;
use rayon::ThreadPoolBuilder;

fn plane(center: Vec3, half: f32) -> Instance {
    let points =
        [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| center + half * vec3(x, y, 0.));
    let mesh = Mesh::new(points.to_vec(), vec![[0, 1, 2], [0, 2, 3]]).unwrap();
    Instance::new(
        mesh,
        Material {
            albedo: Vec3::ONE,
            base_ior: 1.0,
            roughness: 1.0,
            ..Default::default()
        },
    )
}

fn camera() -> Camera {
    Camera {
        eye: 3.0 * Vec3::Z,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.001 },
        ..Default::default()
    }
}

fn options() -> Guiding {
    Guiding {
        paths: 16_384,
        cell_size: 1.0,
        strength: 0.8,
    }
}

fn room() -> Scene {
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.lights = vec![DirectionalLight::new(-Vec3::Z, Vec3::splat(100.0))];
    scene.push(plane(Vec3::ZERO, 0.1));
    // Only this small, non-emitting patch can illuminate the receiver.
    scene.push(plane(vec3(1.7, 0.0, 4.0), 0.45));
    scene
}

fn render(prepared: &PreparedScene<'_>) -> Vec<Vec3> {
    let mut frame = Frame::new(32, 16).unwrap();
    frame.enable_linear();
    prepared.render(&camera(), &mut frame);
    frame.linear
}

#[test]
fn indirect_patch_reduces_variance_and_matches_area_quadrature() {
    let scene = room();
    // Integrate both BRDFs and the geometric coupling independently.
    let mut reference = 0.0;
    let step = 0.9 / 128.0;
    for i in 0..128 {
        for j in 0..128 {
            let offset = |k| (k as f32 + 0.5) * step - 0.45;
            let delta = vec3(1.7 + offset(i), offset(j), 4.0);
            let dir = delta.normalize();
            let relay = scene.instances[1].material.brdf(-Vec3::Z, -dir, -Vec3::Z).x;
            let receiver = scene.instances[0].material.brdf(Vec3::Z, Vec3::Z, dir).x;
            reference += 100.0 * relay * receiver * (dir.z * step).powi(2) / delta.length_squared();
        }
    }
    let tracer = PathTracer {
        samples: 32,
        bounces: 1,
        seed: 52,
    };
    let errors = |prepared: &PreparedScene<'_>| {
        let values = render(prepared);
        let mut mean = 0.0;
        let mut mse = 0.0;
        for v in &values {
            mean += v.x / values.len() as f32;
            mse += (v.x - reference).powi(2) / values.len() as f32;
        }
        (mean, mse)
    };
    let prepared = tracer.prepare(&scene);
    let (_, variance) = errors(&prepared);
    let guided = prepared.with_guiding(&camera(), 2.0, options());
    assert_eq!(guided.guiding_cells(), 1);
    let (mean, guided_variance) = errors(&guided);
    assert!(
        (mean / reference - 1.0).abs() < 0.04,
        "{mean} vs {reference}"
    );
    assert!(
        guided_variance < variance * 0.2,
        "{guided_variance} vs {variance}"
    );
}

#[test]
fn guiding_and_explicit_light_mis_preserve_radiance() {
    let mut scene = room();
    scene.instances.truncate(1);
    scene.lighting.lights.clear();
    scene.lighting.areas.push(AreaLight::new(
        4.0 * Vec3::Z,
        7.0 * Vec3::X,
        -7.0 * Vec3::Y,
        Vec3::ONE,
    ));
    let mut tracer = PathTracer {
        samples: 32,
        bounces: 0,
        seed: 77,
    };
    let mean = |values: Vec<Vec3>| values.iter().map(|v| v.x).sum::<f32>() / values.len() as f32;
    let direct = mean(render(&tracer.prepare(&scene)));
    tracer.bounces = 1;
    let guided = tracer
        .prepare(&scene)
        .with_guiding(&camera(), 2.0, options());
    assert_eq!(guided.guiding_cells(), 1);
    let estimate = mean(render(&guided));
    assert!(
        direct > 0.2 && (estimate / direct - 1.).abs() < 0.02,
        "{estimate} vs {direct}"
    );
}

#[test]
fn guide_is_independent_of_thread_count_and_progressive_batches() {
    let scene = room();
    let run = |workers| {
        ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
            .install(|| {
                let tracer = PathTracer {
                    samples: 16,
                    bounces: 1,
                    seed: 19,
                };
                let prepared = tracer
                    .prepare(&scene)
                    .with_guiding(&camera(), 2.0, options());
                assert!(prepared.guiding_cells() > 0);
                let mut frame = Frame::new(32, 16).unwrap();
                frame.enable_linear();
                let mut view = prepared.progressive(&camera(), &frame);
                view.advance(&mut frame, 3);
                view.advance(&mut frame, 13);
                assert_eq!(frame.linear, render(&prepared));
                frame.linear
            })
    };
    assert_eq!(run(1), run(3));
}

#[test]
fn disabled_or_untrained_guides_leave_pixels_unchanged() {
    let scene = room();
    let prepared = PathTracer::default().prepare(&scene);
    let expected = render(&prepared);
    for paths in [0, 1] {
        let guide = PathTracer::default().prepare(&scene).with_guiding(
            &camera(),
            2.0,
            Guiding { paths, ..options() },
        );
        assert_eq!(guide.guiding_cells(), 0);
        assert_eq!(render(&guide), expected);
    }
}

#[test]
fn hemisphere_bins_roundtrip_and_density_integrates_to_one() {
    let hemisphere = Hemisphere::new(vec3(0.2, 0.7, -0.3).normalize());
    let cell = Histogram {
        bins: std::array::from_fn(|i| i as f64),
        count: 100,
    }
    .freeze(0.8)
    .unwrap();
    let proposal = Proposal {
        hemisphere,
        cdf: &cell.cdf,
        strength: cell.strength,
    };
    let mut mass = 0.0;
    let area = 2.0 * PI / BINS as f32;
    for bin in 0..BINS {
        let d = hemisphere.direction(bin, Vec2::splat(0.5));
        assert!(d.is_normalized() && d.dot(hemisphere.n) > 0.0);
        assert_eq!(hemisphere.bin(d), bin);
        mass += area * proposal.mixture_pdf(d, 1.0 / (2.0 * PI));
    }
    assert!((mass - 1.0).abs() < 1e-5);
}

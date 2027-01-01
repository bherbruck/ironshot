use super::*;
use crate::{Mesh, Projection};
use glam::vec3;
use std::{sync::Arc, time::Instant};

#[test]
fn query_feature_also_requires_acceleration_structure_limits() {
    let feature = wgpu::Features::EXPERIMENTAL_RAY_QUERY;
    let mut limits = wgpu::Limits {
        max_acceleration_structures_per_shader_stage: 1,
        max_blas_geometry_count: 1,
        max_blas_primitive_count: 1,
        max_tlas_instance_count: 1,
        ..Default::default()
    };
    assert!(!crate::gpu::trace::hardware::supported(
        wgpu::Features::empty(),
        &limits
    ));
    assert!(crate::gpu::trace::hardware::supported(feature, &limits));
    limits.max_acceleration_structures_per_shader_stage = 0;
    assert!(!crate::gpu::trace::hardware::supported(feature, &limits));
}

fn portable(device: &GpuPathTracer) -> GpuPathTracer {
    let tracer = GpuPathTracer::from_device(
        device.device().clone(),
        device.queue().clone(),
        device.samples,
        device.bounces,
    )
    .unwrap();
    assert!(!tracer.uses_ray_query());
    tracer
}

#[test]
#[ignore = "requires a GPU"]
fn device_without_opt_in_uses_portable_traversal() {
    let ordinary = GpuPathTracer::headless(1, 1).unwrap();
    let fallback = GpuPathTracer::from_device_with_ray_query(
        ordinary.device().clone(),
        ordinary.queue().clone(),
        1,
        1,
    )
    .unwrap();
    assert!(!ordinary.uses_ray_query());
    assert!(!fallback.uses_ray_query());
}

#[test]
#[ignore = "requires a GPU"]
fn nested_glass_with_ray_queries() {
    let tracer = GpuPathTracer::headless_with_ray_query(256, 2).unwrap();
    if tracer.uses_ray_query() {
        dispersion::check_prism(tracer);
    }
}

#[test]
#[ignore = "requires a GPU"]
fn mirrored_and_moving_instances_preserve_picks_and_mesh_shadows() {
    let mut tracer = GpuPathTracer::headless_with_ray_query(32, 0).unwrap();
    let (mut scene, mut camera) = panel_scene();
    let mesh = &scene.instances[0].mesh;
    let mesh = Mesh::new(
        mesh.positions().to_vec(),
        vec![[0, 0, 0], [0, 1, 2], [0, 2, 3]],
    )
    .unwrap()
    .with_faces(vec![0, 0xff00_1234, 0xff00_5678])
    .unwrap();
    let mesh = Arc::new(mesh);
    scene.instances[0].mesh = mesh.clone();
    scene.instances[0].material = Material {
        albedo: Vec3::ONE,
        base_ior: 1.,
        roughness: 1.,
        ..Material::default()
    };
    camera.projection = Projection::Orthographic { height: 0.05 };
    // A mirrored lamp behind the camera. Each sampled endpoint must
    // ignore its own face, including the offset of the degenerate face.
    scene.push(
        Instance::new(
            mesh.clone(),
            Material {
                emission: Vec3::splat(100.),
                ..Default::default()
            },
        )
        .with_transform(
            Mat4::from_translation(4. * Vec3::Z) * Mat4::from_scale(vec3(-0.1, 0.1, 1.)),
        ),
    );
    let mut frame = Frame::new(24, 24).unwrap();
    frame.enable_linear();
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let expected = 100. * 0.04 / (16. * std::f32::consts::PI);
    let mean = frame.linear().unwrap().iter().copied().sum::<Vec3>() / 576.;
    assert!(mean.abs_diff_eq(Vec3::splat(expected), 0.001), "{mean}");
    assert_eq!(frame.pick(18, 6).unwrap().face, 0xff00_1234);
    assert_eq!(frame.pick(6, 4).unwrap().face, 0xff00_5678);
    let cached = |t: &GpuPathTracer| match &t.world.as_ref().unwrap().acceleration {
        world::Acceleration::RayQuery(hw) => {
            assert_eq!(hw.meshes.len(), 1);
            Some(hw.meshes.values().next().unwrap().clone())
        }
        world::Acceleration::Bvh(_) => None,
    };
    let first = cached(&tracer);
    scene.push(
        Instance::new(mesh, Material::default())
            .with_transform(Mat4::from_translation(3.5 * Vec3::Z)),
    );
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 32);
    assert_eq!(first, cached(&tracer));
    assert!(frame.linear().unwrap().iter().all(|&p| p == Vec3::ZERO));
    scene.instances[2].transform = Mat4::from_translation(vec3(4., 0., 3.5));
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert_eq!(first, cached(&tracer));
    assert!(frame.linear().unwrap().iter().all(|p| p.x > 0.05));
    scene.instances.clear();
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(frame.ids().iter().all(|&id| id == 0));
}

#[test]
#[ignore = "requires a GPU"]
fn glass_over_large_floor_does_not_self_shadow() {
    use crate::product::{Rig, ground};

    let mut query = GpuPathTracer::headless_with_ray_query(32, 8).unwrap();
    if !query.uses_ray_query() {
        return;
    }
    let mut software = portable(&query);
    let mut scene = Scene::default();
    scene.push(Instance::new(
        geometry::sphere(0.5, 64, 32).unwrap(),
        Material::glass(),
    ));
    let (lo, hi) = scene.bounds().unwrap();
    let mut camera = Camera::fit(lo, hi, 16. / 9.).orbit(0., 19f32.to_radians());
    camera.projection = camera.projection.zoomed(1.57);
    Rig::Softbox.apply(&mut scene);
    ground(
        &mut scene,
        Material {
            roughness: 0.75,
            ..Material::srgb([86, 91, 101])
        },
    )
    .unwrap();
    let mut a = Frame::new(160, 90).unwrap();
    a.enable_linear();
    let mut b = a.clone();
    query.render_frame(&scene, &camera, &mut a).unwrap();
    software.render_frame(&scene, &camera, &mut b).unwrap();
    let pixels = a.linear().unwrap();
    let mae = pixels
        .iter()
        .zip(b.linear().unwrap())
        .map(|(x, y)| (*x - *y).abs().element_sum())
        .sum::<f32>()
        / (3 * pixels.len()) as f32;
    eprintln!("Glass over ground, linear RGB MAE {mae:.7}");
    assert!(mae < 0.0005);
}

fn assembly() -> (Scene, Camera) {
    let mut scene = Scene::default();
    let sphere = Arc::new(geometry::sphere(0.46, 192, 96).unwrap());
    for z in [-1., 0., 1.] {
        for x in -2..=2 {
            let material = match x {
                -1 => Material::steel(),
                1 => Material::glass(),
                _ => Material::srgb([202, 112, 55]),
            };
            let scale = vec3(if x > 0 { -1. } else { 1. }, 1., 0.93);
            scene.push(Instance::new(sphere.clone(), material).with_transform(
                Mat4::from_translation(vec3(x as f32, 0., z)) * Mat4::from_scale(scale),
            ));
        }
    }
    scene.push(
        Instance::new(
            geometry::cuboid(vec3(24., 0.1, 24.)).unwrap(),
            Material::default(),
        )
        .with_transform(Mat4::from_translation(-0.51 * Vec3::Y)),
    );
    (
        scene,
        Camera {
            eye: vec3(1.3, 2.1, 4.2),
            target: Vec3::ZERO,
            ..Camera::default()
        },
    )
}

// Measure complete, independently rendered frames including GPU readback.
// Warm both traversal pipelines and report medians without a timing assert.
#[test]
#[ignore = "requires a GPU"]
fn compare_traversal_images_and_median_frame_times() {
    let mut query = GpuPathTracer::headless_with_ray_query(8, 4).unwrap();
    eprintln!(
        "Adapter {:?}, ray query {}",
        query.adapter_name(),
        query.uses_ray_query()
    );
    if !query.uses_ray_query() {
        return;
    }
    let mut software = portable(&query);
    let (scene, camera) = assembly();
    let mut a = Frame::new(384, 216).unwrap();
    let mut b = a.clone();
    let render = |t: &mut GpuPathTracer, f: &mut Frame| {
        let start = Instant::now();
        t.render_frame(&scene, &camera, f).unwrap();
        start.elapsed().as_secs_f64() * 1000.
    };
    render(&mut software, &mut a);
    render(&mut query, &mut b);
    let mut times = [[0.; 5]; 2];
    let [compute, hardware] = &mut times;
    for (sw, hw) in compute.iter_mut().zip(hardware) {
        *sw = render(&mut software, &mut a);
        *hw = render(&mut query, &mut b);
    }
    let [sw, hw] = times.map(|mut v| {
        v.sort_by(f64::total_cmp);
        v[2]
    });
    let n = a.ids().len();
    let err = a
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba().as_chunks::<4>().0)
        .flat_map(|(x, y)| (0..3).map(move |i| x[i].abs_diff(y[i]) as usize))
        .sum::<usize>() as f64
        / (3 * n) as f64;
    let mismatches = (0..n)
        .filter(|&i| {
            a.ids()[i] != b.ids()[i]
                || a.faces()[i] != b.faces()[i]
                || (a.depth()[i] - b.depth()[i]).abs() > 2e-5
        })
        .count();
    let triangles = scene
        .instances
        .iter()
        .map(|i| i.mesh.indices().len())
        .sum::<usize>();
    eprintln!(
        "{triangles} triangles. Compute BVH {sw:.2} ms, ray query {hw:.2} ms, speedup {:.2}x, RGB MAE {err:.4}, pick differences {mismatches}/{n}",
        sw / hw
    );
    assert!(err < 0.8);
    assert!(mismatches < n / 500);
}

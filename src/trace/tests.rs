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

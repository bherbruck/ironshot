use super::*;
use crate::{Material, Mesh, camera::Projection};
use std::sync::Arc;

fn camera() -> Camera {
    Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 2. },
        near: 1.,
        far: 5.,
        ..Camera::default()
    }
}

fn square() -> Mesh {
    Mesh::new(
        vec![
            Vec3::new(-1., -1., 0.),
            Vec3::new(1., -1., 0.),
            Vec3::new(1., 1., 0.),
            Vec3::new(-1., 1., 0.),
        ],
        vec![[0, 1, 2], [0, 3, 2]],
    )
    .unwrap()
}

#[test]
fn no_cracks_across_bands_or_opposite_windings() {
    let mut scene = Scene::default();
    let id = scene.push(Instance::new(square(), Material::default()));
    let mut frame = Frame::new(35, 35).unwrap();
    Rasterizer::default().render(&scene, &camera(), &mut frame);
    assert!(frame.ids.iter().all(|&value| value == id));
    assert!(frame.depth.iter().all(|&z| z == 0.5));
}

#[test]
fn depth_wins_ties_keep_first_and_clearing_removes_stale_hits() {
    let mesh = Arc::new(square());
    let mut scene = Scene::default();
    let mut push = |z| {
        scene.push(
            Instance::new(mesh.clone(), Material::default())
                .with_transform(Mat4::from_translation(Vec3::Z * z)),
        )
    };
    push(0.);
    let nearest = push(1.);
    push(1.);
    push(0.5);
    let mut frame = Frame::new(19, 19).unwrap();
    let mut renderer = Rasterizer::default();
    renderer.render(&scene, &camera(), &mut frame);
    assert!(frame.ids.iter().all(|&id| id == nearest));
    assert!(frame.depth.iter().all(|&z| z == 0.25));
    for instance in &mut scene.instances {
        instance.visible = false;
    }
    renderer.render(&scene, &camera(), &mut frame);
    assert!(frame.ids.iter().all(|&id| id == 0));
    assert!(frame.depth.iter().all(|&z| z == f32::INFINITY));
    let bg = scene.lighting.rgba(scene.lighting.background);
    assert!(
        frame
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&pixel| pixel == bg)
    );
}

#[test]
fn linear_buffer_preserves_hdr_and_background() {
    let mut scene = Scene::default();
    let emission = Vec3::new(4., 2., 1.);
    scene.push(Instance::new(
        square(),
        Material {
            emission,
            ..Material::default()
        },
    ));
    let mut frame = Frame::new(35, 17).unwrap();
    frame.linear.resize(35 * 17, Vec3::NAN);
    Rasterizer::default().render(&scene, &camera(), &mut frame);
    assert_eq!(frame.linear[0], scene.lighting.background);
    assert!(frame.linear[17].cmpge(emission).all());
    for (&linear, &pixel) in frame.linear.iter().zip(frame.rgba.as_chunks::<4>().0) {
        assert_eq!(scene.lighting.rgba(linear), pixel);
    }
}

#[test]
fn clipped_perspective_triangle_is_worker_count_independent() {
    let mesh = Mesh::new(
        vec![
            Vec3::new(-2., -1., 0.),
            Vec3::new(2., -1., 0.),
            Vec3::new(0., 2., 4.),
        ],
        vec![[0, 1, 2]],
    )
    .unwrap();
    let mut scene = Scene::default();
    scene.push(Instance::new(mesh, Material::default()));
    let camera = Camera {
        projection: Projection::Perspective { fov_y: 1.4 },
        ..camera()
    };
    let render = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                let mut frame = Frame::new(81, 53).unwrap();
                Rasterizer::default().render(&scene, &camera, &mut frame);
                frame
            })
    };
    let a = render(1);
    let b = render(4);
    assert!(a.ids.contains(&1));
    assert!(a.ids.contains(&0));
    assert_eq!(a.ids, b.ids);
    assert_eq!(a.depth, b.depth);
    assert_eq!(a.rgba, b.rgba);
}

#[test]
fn smooth_normals_are_perspective_correct() {
    let camera = Camera {
        projection: Projection::Perspective { fov_y: 1. },
        ..camera()
    };
    let vertex = |x, y, w, normal| Vertex {
        clip: glam::Vec4::new(x, y, 0.5, w),
        world: Vec3::ZERO,
        barycentric: normal,
        normal,
    };
    let tri = Triangle::project(
        [
            vertex(-1., 1., 1., Vec3::X),
            vertex(2., 2., 2., Vec3::Y),
            vertex(-4., -4., 4., Vec3::Z),
        ],
        0,
        0,
        &camera,
        Vec2::splat(32.),
    )
    .unwrap();
    let (normal, _) = tri.surface(1. / 3., 1. / 3.);
    let expected = Vec3::new(1., 0.5, 0.25).normalize();
    assert!(normal.abs_diff_eq(expected, 1e-6));
    let bary = tri.barycentric * Vec3::splat(1. / 3.);
    assert!((bary / bary.element_sum()).abs_diff_eq(Vec3::new(4., 2., 1.) / 7., 1e-6));
}

use super::*;
use crate::{Instance, Material, geometry};
use glam::{Quat, vec3};

fn grid(shape: Mesh, count: usize) -> Scene {
    let mesh = Arc::new(shape);
    let mut scene = Scene::default();
    for i in 0..count {
        let offset = vec3((i % 16) as f32 * 3., (i / 16) as f32 * 3., 0.);
        scene.push(
            Instance::new(mesh.clone(), Material::default())
                .with_transform(Mat4::from_translation(offset)),
        );
    }
    scene
}

#[test]
fn repeated_parts_share_a_single_mesh_tree_and_refit_in_place() {
    let mut scene = grid(geometry::cuboid(Vec3::ONE).unwrap(), 64);
    let mut index = Bvh::default();
    assert_eq!(
        index.update(&scene),
        BvhStats {
            meshes: 1,
            built_meshes: 1,
            instances: 64,
            triangles: 12,
            refit: false
        }
    );
    let root = index.top.items.as_ptr();
    let old = index.clone();
    let ray = Ray::new(Vec3::Z * 4., Vec3::NEG_Z);
    assert_eq!(index.intersect(&ray, 0., 10., false).unwrap().instance, 0);
    // Swap two distant poses without touching the underlying geometry.
    scene.instances[0].transform = scene.instances[63].transform;
    scene.instances[63].transform = Mat4::IDENTITY;
    let stats = index.update(&scene);
    assert!(stats.refit);
    assert_eq!(stats.built_meshes, 0);
    assert_eq!(root, index.top.items.as_ptr());
    assert_eq!(index.intersect(&ray, 0., 10., false).unwrap().instance, 63);
    assert_eq!(old.intersect(&ray, 0., 10., false).unwrap().instance, 0);
    assert!(Arc::ptr_eq(
        index.placements[63].geometry.as_ref().unwrap(),
        old.placements[0].geometry.as_ref().unwrap()
    ));
}

#[test]
fn changes_to_visibility_or_mesh_identity_refresh_the_correct_parts() {
    let mut scene = grid(geometry::cuboid(Vec3::ONE).unwrap(), 2);
    let mut index = Bvh::new(&scene);
    let ray = Ray::new(Vec3::Z * 4., Vec3::NEG_Z);
    scene.instances[0].visible = false;
    let stats = index.update(&scene);
    assert!(!stats.refit);
    assert_eq!(stats.instances, 1);
    assert!(index.intersect(&ray, 0., 10., false).is_none());
    scene.instances[0].visible = true;
    assert_eq!(index.update(&scene).built_meshes, 0);
    scene.instances[0].mesh = Arc::new(geometry::cuboid(Vec3::splat(2.)).unwrap());
    let stats = index.update(&scene);
    assert_eq!((stats.meshes, stats.built_meshes), (2, 1));
    assert_eq!(index.intersect(&ray, 0., 10., false).unwrap().distance, 3.);
    scene.instances.reverse();
    assert_eq!(index.update(&scene).built_meshes, 0);
    assert_eq!(index.intersect(&ray, 0., 10., false).unwrap().instance, 1);
    scene.instances.clear();
    assert_eq!(index.update(&scene), BvhStats::default());
    assert!(index.intersect(&ray, 0., 10., true).is_none());
}

#[test]
fn reflected_nonuniform_instance_preserves_medium_and_world_ray_distance() {
    let mut scene = grid(geometry::cuboid(Vec3::splat(2.)).unwrap(), 1);
    let rotation = Quat::from_rotation_y(0.73);
    let center = vec3(1., 2., -3.);
    scene.instances[0].transform =
        Mat4::from_scale_rotation_translation(vec3(2., 1., -0.25), rotation, center);
    let index = Bvh::new(&scene);
    let axis = rotation * Vec3::Z;
    let ray = Ray::new(center + axis * 3., -axis);
    let entry = index.intersect(&ray, 0., 3., false).unwrap();
    let exit = index.intersect(&ray, 3., 4., false).unwrap();
    assert!(entry.front_face);
    assert!(!exit.front_face);
    assert!(entry.normal.abs_diff_eq(axis, 1e-5));
    assert!(exit.normal.abs_diff_eq(axis, 1e-5));
    assert!((entry.distance - 2.75).abs() < 1e-5);
    assert!((exit.distance - 3.25).abs() < 1e-5);
    assert!(index.intersect(&ray, 0., 2.7, true).is_none());
    assert!(index.intersect(&ray, 0., 2.8, true).is_some());
}

#[test]
fn texture_coordinates_and_shading_normals_follow_original_vertex_order() {
    let normals = [
        Vec3::Z,
        vec3(1., 0., 1.).normalize(),
        vec3(0., 1., 1.).normalize(),
    ];
    let mesh = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]])
        .unwrap()
        .with_normals(normals.to_vec())
        .unwrap();
    let mut scene = grid(mesh, 1);
    let model = Mat4::from_scale(vec3(-2., 3., 1.5));
    scene.instances[0].transform = model;
    let index = Bvh::new(&scene);
    let origin = model.transform_point3(vec3(0.3, 0.5, 1.));
    let hit = index
        .intersect(&Ray::new(origin, Vec3::NEG_Z), 0., 3., false)
        .unwrap();
    let weights = vec3(0.2, 0.3, 0.5);
    assert!(weights.abs_diff_eq(hit.weights, 1e-6));
    let n = Mat3::from_cols(normals[0], normals[1], normals[2]) * weights;
    let expected = (Mat3::from_mat4(model).inverse().transpose() * n).normalize();
    assert!(
        index
            .smooth_normal(&scene, &hit, Vec3::Z)
            .abs_diff_eq(expected, 1e-6)
    );
}

#[test]
fn refit_and_fresh_build_agree_across_animated_poses() {
    let mut scene = grid(geometry::torus(0.72, 0.21, 16, 8).unwrap(), 24);
    let mut index = Bvh::new(&scene);
    for step in [9, 0, 5, 2] {
        for (i, object) in scene.instances.iter_mut().enumerate() {
            let a = step as f32 * 0.42 + i as f32 * 1.17;
            object.transform = Mat4::from_scale_rotation_translation(
                vec3(1., 0.8, 1.2),
                Quat::from_rotation_x(a),
                vec3(a.sin() * 3., a.cos() * 2., (a * 2.).sin()),
            );
        }
        assert!(index.update(&scene).refit);
        let fresh = Bvh::new(&scene);
        for k in 0..400 {
            let ray = Ray::new(
                vec3((k % 20) as f32 * 0.4 - 4., (k / 20) as f32 * 0.3 - 3., 5.),
                Vec3::NEG_Z,
            );
            let trace = |bvh: &Bvh| {
                bvh.intersect(&ray, 0., 10., false).map(|h| {
                    (
                        h.instance,
                        h.face,
                        h.distance,
                        h.normal,
                        h.weights,
                        h.front_face,
                    )
                })
            };
            assert_eq!(trace(&index), trace(&fresh));
        }
    }
}

// cargo test --release --lib bvh_update_cost -- --ignored --nocapture
#[test]
#[ignore = "manual wall-clock comparison of moving assembly acceleration updates"]
fn bvh_update_cost() {
    use std::{hint::black_box, time::Instant};
    let mut scene = grid(geometry::sphere(1., 96, 48).unwrap(), 256);
    let mut cache = Bvh::new(&scene);
    let frames = 60;
    let run = |scene: &mut Scene, cache: &mut Bvh, reuse: bool| {
        let start = Instant::now();
        for i in 0..frames {
            for (j, instance) in scene.instances.iter_mut().enumerate() {
                instance.transform.w_axis.z = (i as f32 * 0.05 + j as f32).sin();
            }
            if reuse {
                let stats = black_box(cache.update(scene));
                assert_eq!(stats.built_meshes, 0);
            } else {
                black_box(Bvh::new(scene));
            }
        }
        start.elapsed() / frames
    };
    let cold = run(&mut scene, &mut cache, false);
    let warm = run(&mut scene, &mut cache, true);
    eprintln!(
        "{:?}, average rebuild {cold:?}, refit {warm:?}",
        cache.stats()
    );
}

#[test]
fn bevel_only_changes_shading_near_eligible_edges() {
    let scene = grid(geometry::cuboid(Vec3::ONE).unwrap(), 3);
    let mut index = Bvh::default();
    index.set_bevel(0.1, 1.);
    index.update(&scene);
    let sample = |index: &Bvh, x: f32| {
        let ray = Ray::new(vec3(x, 0., 1.), Vec3::NEG_Z);
        let hit = index.intersect(&ray, 0., 1., false).unwrap();
        assert_eq!(hit.normal, Vec3::Z);
        assert_eq!(hit.distance, 0.5);
        index.smooth_normal(&scene, &hit, Vec3::Z)
    };
    assert_eq!(sample(&index, 0.49), Vec3::Z);
    index.set_bevel(0.1, std::f32::consts::FRAC_PI_2);
    assert_eq!(sample(&index, 0.), Vec3::Z);
    assert_eq!(sample(&index, 0.35), Vec3::Z);
    assert!(sample(&index, 0.49).x > 0.5);
    assert!(sample(&index, -0.49).x < -0.5);
    index.set_bevel(0., 1.6);
    assert_eq!(sample(&index, 0.49), Vec3::Z);
}

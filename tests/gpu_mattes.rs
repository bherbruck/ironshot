#![cfg(all(feature = "gpu", not(target_arch = "wasm32")))]

use ironshot::{
    AlphaMode, Camera, Instance, Material, Mesh, Projection, Scene,
    glam::{Mat4, Vec2, Vec3, vec3},
    gpu::{GpuRenderer, mattes},
    texture::{Filter, Texture, TextureMap, TextureSet},
    trace::passes::{Coverage, MaterialIds, Passes, View},
};
use std::sync::Arc;

fn sheet() -> Arc<Mesh> {
    Arc::new(
        Mesh::new(
            vec![vec3(-3., -3., 0.), vec3(6., -3., 0.), vec3(-3., 6., 0.)],
            vec![[0, 1, 2]],
        )
        .unwrap()
        .with_uvs(vec![
            Vec2::new(-1., 0.),
            Vec2::new(3.5, 0.),
            Vec2::new(-1., 1.),
        ])
        .unwrap(),
    )
}

fn camera() -> Camera {
    Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.8 },
        ..Camera::default()
    }
}

fn compare(gpu: &[Coverage], cpu: &[Coverage]) {
    assert_eq!(gpu.len(), cpu.len());
    for (i, (actual, expected)) in gpu.iter().zip(cpu).enumerate() {
        for (&(id, weight), &(other_id, other)) in actual.0.iter().zip(&expected.0) {
            assert_eq!(id, other_id, "pixel {i}, {actual:?} vs {expected:?}");
            assert!(
                (weight - other).abs() < 2e-5,
                "pixel {i}, {actual:?} vs {expected:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires a native GPU"]
fn aggregate_shared_material_before_truncating_the_object_ranks() {
    let camera = camera();
    let mut scene = Scene::default();
    let panel = sheet();
    let material = Material {
        alpha_mode: AlphaMode::Blend,
        opacity: 0.125,
        ..Material::default()
    };
    for i in 0..16 {
        scene.push(
            Instance::new(panel.clone(), material)
                .with_transform(Mat4::from_translation(Vec3::Z * (1. - 0.1 * i as f32))),
        );
    }
    scene.instances.reverse();
    let front = u32::MAX - 5;
    scene.instances.last_mut().unwrap().id = front;
    let view = View::new(&scene, &camera);
    let size = [9, 7];
    let common = u32::MAX;
    // Ten rear layers share a material. None enters the first six
    // objects, yet together they are the leading material contribution.
    let mut ids = MaterialIds::default();
    for i in &scene.instances {
        ids.assign(
            i.id,
            if (7..=16).contains(&i.id) {
                common
            } else {
                i.id
            },
        )
        .unwrap();
    }
    let cpu = Passes::render_with_materials(size, view, None, None, &[], 1, &ids).unwrap();
    let gpu = GpuRenderer::headless().unwrap();
    let (objects, materials) = mattes::render(gpu.device(), gpu.queue(), size, view, &[], 1, |i| {
        ids.get(i.id)
    })
    .unwrap();
    compare(&objects, cpu.coverage());
    compare(&materials, cpu.material_coverage().unwrap());
    let passes = Passes::from_coverage(size, view, None, None, objects, materials, &ids).unwrap();
    let expected = 0.875_f32.powi(6) * (1. - 0.875_f32.powi(10));
    for (object, material) in passes
        .coverage()
        .iter()
        .zip(passes.material_coverage().unwrap())
    {
        assert_eq!(object.0[0], (front, 0.125));
        assert_eq!(material.0[0].0, common);
        assert!((material.0[0].1 - expected).abs() < 1e-6);
        assert_eq!(material.0[1], object.0[0]);
    }
}

#[test]
#[ignore = "requires a native GPU"]
fn exposure_jitter_lens_and_mirrored_alpha_maps_match_cpu_visibility() {
    let camera = Camera {
        projection: Projection::Perspective { fov_y: 0.4 },
        lens_radius: 0.08,
        focus_distance: Some(3.),
        ..camera()
    };
    let mut scene = Scene::default();
    let panel = sheet();
    let mut base = TextureMap::new(
        Texture::from_rgba8(2, 1, vec![255, 255, 255, 0, 255, 255, 255, 128]).unwrap(),
    );
    base.filter = Filter::Nearest;
    let textures = TextureSet {
        base_color: Some(base),
        ..Default::default()
    };
    let glass = Material {
        alpha_mode: AlphaMode::Blend,
        opacity: 0.5,
        ..Material::default()
    };
    let mirrored = Mat4::from_scale(vec3(-1., 1., 1.));
    scene.push(
        Instance::new(panel.clone(), glass)
            .with_textures(textures)
            .with_transform(Mat4::from_translation(vec3(-0.12, 0., 1.)) * mirrored),
    );
    scene.push(Instance::new(panel.clone(), Material::default()));
    scene.push(Instance::new(panel, Material::default()));
    scene.instances[2].visible = false;
    let mut moved = scene.clone();
    moved.instances[0].transform = Mat4::from_translation(vec3(0.18, 0., 1.)) * mirrored;
    moved.instances[0].material.alpha_mode = AlphaMode::Mask { cutoff: 0.25 };
    let center = View::new(&scene, &camera);
    let exposure = [(center, 1.), (center, 0.), (View::new(&moved, &camera), 2.)];
    let size = [23, 17];
    let samples = 32;
    let cpu = Passes::render(size, center, None, None, &exposure, samples).unwrap();
    let gpu = GpuRenderer::headless().unwrap();
    let (objects, materials) = mattes::render(
        gpu.device(),
        gpu.queue(),
        size,
        center,
        &exposure,
        samples,
        |_| 42,
    )
    .unwrap();
    compare(&objects, cpu.coverage());
    assert!(objects.iter().any(|c| c.0[1].1 > 0.));
    assert!(objects.iter().any(|c| c.0[1].0 == 0));
    assert!(
        materials
            .iter()
            .all(|c| c.0[0].0 == 42 && (c.0[0].1 - 1.).abs() < 1e-5 && c.0[1].0 == 0)
    );
}

#[test]
#[ignore = "requires a native GPU"]
fn equal_shutter_weights_rank_integer_ids_and_reject_invalid_inputs() {
    let mut scene = Scene::default();
    let camera = camera();
    let panel = sheet();
    let first = scene.push(Instance::new(panel.clone(), Material::default()));
    let second = scene.push(Instance::new(panel, Material::default()));
    scene.instances[0].visible = false;
    let mut other = scene.clone();
    other.instances[0].visible = true;
    other.instances[1].visible = false;
    let center = View::new(&scene, &camera);
    let exposure = [(center, 1.), (View::new(&other, &camera), 1.)];
    let gpu = GpuRenderer::headless().unwrap();
    let (objects, materials) = mattes::render(
        gpu.device(),
        gpu.queue(),
        [1, 1],
        center,
        &exposure,
        1,
        |i| 10 - i.id,
    )
    .unwrap();
    assert_eq!(&objects[0].0[..2], &[(first, 0.5), (second, 0.5)]);
    assert_eq!(
        &materials[0].0[..2],
        &[(10 - second, 0.5), (10 - first, 0.5)]
    );
    assert!(mattes::render(gpu.device(), gpu.queue(), [1, 1], center, &[], 1, |_| 0).is_err());
    let invalid = Camera { near: 0., ..camera };
    let bad = [(center, 1.), (View::new(&scene, &invalid), 1.)];
    assert!(mattes::render(gpu.device(), gpu.queue(), [1, 1], center, &bad, 1, |_| 1).is_err());
}

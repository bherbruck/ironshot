use super::*;
use crate::{Instance, Material, geometry};
use glam::{Mat4, Vec3};

#[test]
#[ignore = "requires a GPU"]
fn progressive_paths_preserve_keys_and_reset_on_edits() {
    let mut tracer = GpuPathTracer::headless(1, 2).unwrap();
    eprintln!("Tracing on {:?}", tracer.adapter_name());
    let mut scene = Scene::default();
    let cube = geometry::cuboid(Vec3::ONE).unwrap();
    let labels = vec![0xfedcba98; cube.indices().len()];
    let cube = cube.with_faces(labels).unwrap();
    let id = scene.push(Instance::new(cube, Material::default()));
    let camera = Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        ..Camera::default()
    };
    let mut frame = Frame::new(49, 37).unwrap();
    frame.enable_linear();
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    let first = frame.clone();
    let hit = frame.pick(24, 18).unwrap();
    assert_eq!((hit.id, hit.face), (id, 0xfedcba98));
    assert!(hit.depth > 0. && hit.depth < 1.);
    assert!(frame.pick(0, 0).is_none());
    assert_eq!(frame.depth()[0], f32::INFINITY);
    assert!(frame.linear().unwrap().iter().all(|c| c.is_finite()));
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 2);
    assert_eq!(first.ids(), frame.ids());
    assert_ne!(first.rgba(), frame.rgba());
    let accumulated = frame.clone();
    tracer.samples = 2;
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert_eq!(accumulated.rgba(), frame.rgba());
    tracer.samples = 1;
    tracer.reset();
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(first.rgba(), frame.rgba());
    scene.instances[0].material = Material::glass();
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 1);
    assert_ne!(first.rgba(), frame.rgba());
    scene.instances[0].transform = Mat4::from_translation(Vec3::X * 4.);
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 1);
    assert!(frame.ids().iter().all(|&id| id == 0));
    scene.instances.clear();
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 1);
    assert!(frame.ids().iter().all(|&id| id == 0));
}

fn panel_scene() -> (Scene, Camera) {
    let mesh = crate::Mesh::new(
        vec![
            Vec3::new(-1., -1., 0.),
            Vec3::new(1., -1., 0.),
            Vec3::new(1., 1., 0.),
            Vec3::new(-1., 1., 0.),
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    )
    .unwrap()
    .with_uvs(vec![
        glam::Vec2::ZERO,
        glam::Vec2::X,
        glam::Vec2::ONE,
        glam::Vec2::Y,
    ])
    .unwrap();
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.lights.clear();
    scene.push(Instance::new(mesh, Material::default()));
    (
        scene,
        Camera {
            eye: Vec3::Z * 3.,
            target: Vec3::ZERO,
            ..Camera::default()
        },
    )
}

#[test]
#[ignore = "requires a GPU"]
fn shadows_block_area_and_directional_lights() {
    let mut tracer = GpuPathTracer::headless(6, 0).unwrap();
    let (mut scene, camera) = panel_scene();
    let mut frame = Frame::new(31, 31).unwrap();
    frame.enable_linear();
    let source = Vec3::new(2., 0., 2.);
    scene
        .lighting
        .lights
        .push(crate::DirectionalLight::new(source, Vec3::ONE));
    scene.lighting.areas.push(crate::shading::AreaLight::new(
        source,
        Vec3::X * 0.3,
        -Vec3::Y * 0.3,
        Vec3::splat(50.),
    ));
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let center = 15 * 31 + 15;
    assert!(frame.linear().unwrap()[center].x > 0.05);
    let blocker = geometry::cuboid(Vec3::splat(0.6)).unwrap();
    scene.push(
        Instance::new(blocker, Material::default())
            .with_transform(Mat4::from_translation(source * 0.5)),
    );
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert_eq!(frame.ids()[center], 1);
    assert_eq!(frame.linear().unwrap()[center], Vec3::ZERO);
}

#[test]
#[ignore = "requires a GPU"]
fn hdr_environment_and_texture_maps_are_linear() {
    use crate::texture::{Texture, TextureMap, TextureSet};
    let mut tracer = GpuPathTracer::headless(4, 1).unwrap();
    let (mut scene, camera) = panel_scene();
    let mut frame = Frame::new(27, 27).unwrap();
    frame.enable_linear();
    scene.instances[0].material.emission = Vec3::splat(2.);
    let tex = Texture::from_rgba8(1, 1, vec![128, 0, 255, 255]).unwrap();
    let maps = TextureSet {
        emission: Some(TextureMap::new(tex)),
        ..TextureSet::default()
    };
    scene.instances[0].textures = Some(maps.into());
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let center = 27 * 13 + 13;
    let pixel = frame.linear().unwrap()[center];
    let expected = 2. * crate::shading::srgb([128, 0, 255]);
    assert!(pixel.abs_diff_eq(expected, 0.001), "{pixel} != {expected}");
    scene.lighting.hdri = Some(
        crate::shading::Hdri::new(1, 1, vec![Vec3::new(0., 4., 0.)])
            .unwrap()
            .into(),
    );
    scene.instances[0].material = Material {
        metallic: 1.,
        albedo: Vec3::ONE,
        roughness: 0.01,
        ..Material::default()
    };
    // Test the analytic terminal estimate without Monte Carlo variance.
    tracer.bounces = 0;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 4);
    let pixel = frame.linear().unwrap()[center];
    assert_eq!(pixel, Vec3::Y * 4.);
    tracer.bounces = 1;
    tracer.samples = 64;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    let pixel = frame.linear().unwrap()[center];
    assert!(pixel.abs_diff_eq(Vec3::Y * 4., 0.4), "{pixel}");
}

#[test]
#[ignore = "requires a GPU"]
fn mirror_reflects_a_skew_card_without_double_counting_it() {
    let (mut scene, camera) = panel_scene();
    scene.instances[0].material = Material {
        metallic: 1.,
        albedo: Vec3::ONE,
        roughness: 0.01,
        anisotropy: 0.7,
        ..Material::default()
    };
    // Tiny gloss footprint relative to the card. A light-only estimator
    // would rarely hit the peak, while the BSDF always sees the card.
    let white = Vec3::splat(2.);
    scene.lighting.areas.push(crate::shading::AreaLight::new(
        Vec3::Z * 2.,
        Vec3::X * 2.,
        -Vec3::Y + Vec3::X * 0.1,
        white,
    ));
    let mut tracer = GpuPathTracer::headless(8, 1).unwrap();
    let mut frame = Frame::new(35, 35).unwrap();
    frame.enable_linear();
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let mirror = frame.linear().unwrap()[35 * 17 + 17];
    assert!(mirror.abs_diff_eq(white, 0.02), "{mirror}");
    scene.lighting.areas[0].v *= -1.;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(frame.linear().unwrap()[35 * 17 + 17], Vec3::ZERO);
}

#[test]
#[ignore = "requires a GPU"]
fn nested_glass_tracks_each_distance_and_samples_volume_scattering() {
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ONE;
    scene.lighting.lights.clear();
    // With matched indices both shells transmit straight through. Each
    // contributes one unit of distance and halves a different channel.
    for (size, channel) in [(2., Vec3::X), (1., Vec3::Y)] {
        let glass = Material {
            base_ior: 1.,
            roughness: 0.,
            absorption: channel * std::f32::consts::LN_2,
            ..Material::glass()
        };
        scene.push(Instance::new(
            geometry::cuboid(Vec3::splat(size)).unwrap(),
            glass,
        ));
    }
    scene.instances[1].transform = Mat4::from_scale(Vec3::new(-1., 1., 1.));
    let camera = Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: crate::Projection::Orthographic { height: 0.5 },
        ..Camera::default()
    };
    let mut tracer = GpuPathTracer::headless(16, 5).unwrap();
    let mut frame = Frame::new(7, 9).unwrap();
    frame.enable_linear();
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    for &v in frame.linear().unwrap() {
        assert!(
            v.z > 0. && (v / v.z).abs_diff_eq(Vec3::new(0.5, 0.5, 1.), 0.001),
            "{v}"
        );
    }
    // In a very dense outer shell all paths consume their bounce budget
    // before reaching the inner boundary or the environment.
    scene.instances[0].material.scattering = 1e6;
    scene.instances[0].material.phase_g = 0.99;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 16);
    let avg = frame.linear().unwrap().iter().copied().sum::<Vec3>() / 63.;
    assert!(avg.max_element() < 0.01, "{avg}");
}

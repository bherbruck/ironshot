use super::*;
use crate::{Instance, Material, geometry};
use glam::{Mat4, Vec3};

mod caustics;
mod dispersion;
mod emitters;
mod guiding;
mod hardware;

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
    // A terminal BSDF visibility sample should still resolve the mirror.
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
    // All of these rays see the same uniform light. Average the constant
    // footprint so a single rare near-specular card sample cannot dominate.
    let mirror = (14..=20)
        .flat_map(|y| (14..=20).map(move |x| 35 * y + x))
        .map(|i| frame.linear().unwrap()[i])
        .sum::<Vec3>()
        / 49.;
    assert!(mirror.abs_diff_eq(white, 0.02), "{mirror}");
    // Also verify convergence of the single center pixel.
    tracer.samples = 512;
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(frame.linear().unwrap()[35 * 17 + 17].abs_diff_eq(white, 0.02));
    scene.lighting.areas[0].v *= -1.;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(frame.linear().unwrap()[35 * 17 + 17], Vec3::ZERO);
}

#[test]
#[ignore = "requires a GPU"]
fn glossy_filter_only_regularizes_indirect_paths_and_resets_history() {
    let (mut scene, mut camera) = panel_scene();
    camera.projection = crate::Projection::Orthographic { height: 0.1 };
    scene.lighting.areas.push(crate::shading::AreaLight::new(
        Vec3::new(0.8, 0., 2.),
        Vec3::X * 0.8,
        -Vec3::Y * 0.8,
        Vec3::splat(12.),
    ));
    let mut tracer = GpuPathTracer::headless(64, 6).unwrap();
    let mut frame = Frame::new(24, 24).unwrap();
    frame.enable_linear();
    // One diffuse bounce followed by an unobstructed light.
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let direct = frame.linear().unwrap().to_vec();
    tracer.glossy_filter = 0.;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 64);
    assert_eq!(direct, frame.linear().unwrap());

    // A dielectric slab between the receiver and the light gives the
    // diffuse bounce two additional interfaces to pass through.
    scene.push(
        Instance::new(
            geometry::cuboid(Vec3::new(4., 4., 0.5)).unwrap(),
            Material {
                roughness: 0.,
                ..Material::glass()
            },
        )
        .with_transform(Mat4::from_translation(Vec3::Z * 0.4)),
    );
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let clear = frame.clone();
    tracer.glossy_filter = 1.;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(tracer.accumulated_samples(), 64);
    assert_eq!(frame.ids(), clear.ids());
    assert_eq!(frame.depth(), clear.depth());
    let stats = |f: &Frame| {
        let pixels = f.linear().unwrap();
        let mean = pixels.iter().map(|c| c.x).sum::<f32>() / pixels.len() as f32;
        let variance =
            pixels.iter().map(|c| (c.x - mean).powi(2)).sum::<f32>() / pixels.len() as f32;
        (mean, variance)
    };
    let (mean, variance) = stats(&clear);
    let (filtered, filtered_variance) = stats(&frame);
    eprintln!(
        "Glass receiver at 64 spp: mean {mean} -> {filtered}, variance {variance} -> {filtered_variance}"
    );
    assert!(filtered > 0. && filtered < mean && filtered_variance < variance);
    for invalid in [-1., f32::NAN, f32::INFINITY] {
        tracer.glossy_filter = invalid;
        assert!(tracer.render_frame(&scene, &camera, &mut frame).is_err());
    }
}

#[test]
#[ignore = "requires a GPU"]
fn internal_reflection_cannot_see_the_sky_at_the_bounce_limit() {
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ONE;
    scene.lighting.lights.clear();
    scene.push(Instance::new(
        geometry::cuboid(Vec3::splat(2.)).unwrap(),
        Material {
            roughness: 0.,
            ..Material::glass()
        },
    ));
    // Looking diagonally from inside a cube, every interface exceeds the
    // critical angle. Each reflection only flips a direction component.
    let mut camera = Camera {
        eye: Vec3::ZERO,
        target: Vec3::new(0.92, 1., 1.07),
        projection: crate::Projection::Orthographic { height: 0.02 },
        ..Camera::default()
    };
    let mut tracer = GpuPathTracer::headless(4, 4).unwrap();
    let mut frame = Frame::new(8, 8).unwrap();
    frame.enable_linear();
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(frame.ids().iter().all(|&id| id == 1));
    assert!(frame.linear().unwrap().iter().all(|&c| c == Vec3::ZERO));

    // A normal ray through the same solid can reach the environment.
    camera.target = Vec3::Z;
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(frame.linear().unwrap().iter().all(|c| c.x > 0.));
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

#[test]
#[ignore = "requires a GPU"]
fn concentrated_panorama_converges_faster_than_bsdf_only() {
    use std::f32::consts::PI;
    let (mut scene, mut camera) = panel_scene();
    camera.projection = crate::Projection::Orthographic { height: 1. };
    scene.instances[0].material = Material {
        albedo: Vec3::ONE,
        base_ior: 1.,
        ..Material::default()
    };
    // One bright pixel near +Z, rotated into place from a quarter-turn
    // away. Every point on this flat white panel has the same irradiance.
    const WIDTH: usize = 256;
    const HEIGHT: usize = 128;
    const SUN: f32 = 4096.;
    let mut sky = vec![Vec3::ZERO; WIDTH * HEIGHT];
    sky[(HEIGHT / 2 - 1) * WIDTH + WIDTH / 4 - 1] = Vec3::splat(SUN);
    let dome = crate::shading::Hdri::new(WIDTH as u32, HEIGHT as u32, sky)
        .unwrap()
        .with_rotation(-PI / 2.)
        .unwrap();
    scene.lighting.hdri = Some(dome.into());
    let mut frame = Frame::new(32, 32).unwrap();
    frame.enable_linear();
    let mut tracer = GpuPathTracer::headless(8, 1).unwrap();
    // Integrate L*cos(theta_surface)/pi over the spherical patch.
    // The Schlick grazing term here is below single-precision resolution.
    let d = PI / HEIGHT as f32;
    let expected = SUN / PI * d.sin() * (d * 0.5 + (2. * d).sin() * 0.25);
    let mae = |frame: &Frame| {
        let pixels = frame.linear().unwrap();
        pixels.iter().map(|v| (v.x - expected).abs()).sum::<f32>() / pixels.len() as f32
    };
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let combined = mae(&frame);
    // Disable only the direct proposal, preserving the packed panorama,
    // camera, path count and seed. Escaping BSDF samples now use weight one.
    tracer.world.as_mut().unwrap().distribution.enabled = false;
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let baseline = mae(&frame);
    eprintln!(
        "Concentrated HDRI at 8 spp: reference {expected:.6}, MAE with MIS {combined:.6}, BSDF only {baseline:.6}"
    );
    assert!(combined < expected * 0.01 && combined < baseline * 0.05);
}

#[test]
#[ignore = "requires a GPU"]
fn glass_mis_weights_only_the_competing_reflection() {
    let (mut scene, mut camera) = panel_scene();
    camera.projection = crate::Projection::Orthographic { height: 1. };
    // A single interface, with a green reflection hemisphere and a red
    // transmission hemisphere. The secondary ray sees the full panorama on
    // transmission because direct lighting only samples the reflective side.
    scene.lighting.hdri = Some(
        crate::shading::Hdri::new(4, 1, vec![Vec3::X, Vec3::Y, Vec3::Y, Vec3::X])
            .unwrap()
            .into(),
    );
    let mut tracer = GpuPathTracer::headless(64, 1).unwrap();
    let mut frame = Frame::new(24, 24).unwrap();
    frame.enable_linear();
    for roughness in [0., 0.15] {
        // At a smooth unobstructed interface, both Fresnel outcomes are
        // available without a second path. A single sample should be exact.
        tracer.samples = if roughness == 0. { 1 } else { 64 };
        scene.instances[0].material = Material {
            roughness,
            base_ior: 1.5,
            ..Material::glass()
        };
        tracer.render_frame(&scene, &camera, &mut frame).unwrap();
        let values = frame.linear().unwrap();
        let avg = values.iter().copied().sum::<Vec3>() / values.len() as f32;
        let expected = Vec3::new(0.96 / (1.5 * 1.5), 0.04, 0.);
        if roughness == 0. {
            assert!(values.iter().all(|c| c.abs_diff_eq(expected, 0.0005)));
        }
        assert!(
            avg.abs_diff_eq(expected, 0.005),
            "roughness={roughness}, average={avg}"
        );
    }
}

#[test]
#[ignore = "requires a GPU"]
fn repeated_banded_frames_are_identical() {
    let mut tracer = GpuPathTracer::headless(96, 6).unwrap();
    let mut scene = crate::demo::scene().unwrap();
    assert!(crate::product::Rig::Strip.apply(&mut scene));
    crate::demo::animate(&mut scene, 0.22);
    // Non-aligned final band exercises the lower image boundary.
    let mut frame = Frame::new(521, 349).unwrap();
    frame.enable_linear();
    let camera = crate::demo::camera(frame.aspect()).orbit(-20_f32.to_radians(), 0.);
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let expected = frame.clone();
    assert!(frame.ids.iter().any(|&id| id != 0));
    for i in 1..16 {
        tracer.render_frame(&scene, &camera, &mut frame).unwrap();
        // Small changes in primary rays can alter picks or depth before
        // half-float rounding and the display transform hide them.
        assert!(frame.ids == expected.ids, "IDs in frame {i}");
        assert!(frame.faces == expected.faces, "faces in frame {i}");
        assert!(frame.depth == expected.depth, "depth in frame {i}");
        assert!(frame.linear == expected.linear, "radiance in frame {i}");
        assert!(frame.rgba == expected.rgba, "color in frame {i}");
    }
}

use super::*;
use crate::{
    Mesh, Projection,
    texture::{Texture, TextureMap, TextureSet},
};
use glam::vec3;

fn receiver() -> (Scene, Camera) {
    let (mut scene, mut camera) = panel_scene();
    camera.projection = Projection::Orthographic { height: 0.05 };
    scene.instances[0].material = Material {
        base_ior: 1.,
        albedo: Vec3::ONE,
        roughness: 1.,
        ..Material::default()
    };
    (scene, camera)
}

fn lamp(scene: &Scene, half: f32, emission: Vec3) -> Instance {
    let mesh = scene.instances[0].mesh.clone();
    Instance::new(
        mesh,
        Material {
            emission,
            ..Material::default()
        },
    )
    .with_transform(
        Mat4::from_translation(4. * Vec3::Z) * Mat4::from_scale(vec3(-half, half, half)),
    )
}

#[test]
#[ignore = "requires a GPU"]
fn small_textured_panel_lights_diffuse_receivers_and_casts_shadows() {
    let (mut scene, camera) = receiver();
    // The camera looks away from the light. Both back faces emit, and the
    // reflected path still needs a shadow test at the last allowed bounce.
    let texture = Texture::from_rgba8(1, 1, vec![255, 128, 0, 255]).unwrap();
    let maps = TextureSet {
        emission: Some(TextureMap::new(texture)),
        ..Default::default()
    };
    scene.push(lamp(&scene, 0.1, Vec3::splat(100.)).with_textures(maps));
    let mut tracer = GpuPathTracer::headless(32, 0).unwrap();
    let mut frame = Frame::new(24, 24).unwrap();
    frame.enable_linear();
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    // Tiny square at normal incidence: projected solid angle is A / d²
    // with less than 0.4% variation over these light and receiver extents.
    let expected =
        crate::shading::srgb([255, 128, 0]) * (100. * 0.04 / (16. * std::f32::consts::PI));
    let mean = frame.linear().unwrap().iter().copied().sum::<Vec3>() / 576.;
    assert!(
        mean.abs_diff_eq(expected, 0.001),
        "{mean} expected {expected}"
    );
    assert_eq!(tracer.world.as_ref().unwrap().emitters.count, 2 * 32 * 32);

    // A blocker between camera and light leaves primary visibility intact.
    let blocked =
        lamp(&scene, 0.25, Vec3::ZERO).with_transform(Mat4::from_translation(3.5 * Vec3::Z));
    scene.push(blocked);
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(frame.linear().unwrap().iter().all(|&c| c == Vec3::ZERO));
    scene.instances[1].visible = false;
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert_eq!(tracer.world.as_ref().unwrap().emitters.count, 0);
}

#[test]
#[ignore = "requires a GPU"]
fn mesh_emitter_inside_scattering_glass_matches_single_scatter_integral() {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::ZERO;
    let camera = Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.01 },
        ..Default::default()
    };
    let sigma = 0.4_f32;
    let medium = Material {
        base_ior: 1.,
        roughness: 0.,
        scattering: sigma,
        ..Material::glass()
    };
    scene.push(Instance::new(
        geometry::cuboid(vec3(4., 4., 2.)).unwrap(),
        medium,
    ));
    // A small off-axis source entirely inside the medium. Camera rays miss
    // it unless they scatter. Two bounces allow entry and one such event.
    let vertices = vec![
        vec3(1., -0.05, -0.05),
        vec3(1., 0.05, -0.05),
        vec3(1., 0.05, 0.05),
        vec3(1., -0.05, 0.05),
    ];
    scene.push(Instance::new(
        Mesh::new(vertices, vec![[0, 1, 2], [0, 2, 3]]).unwrap(),
        Material {
            emission: Vec3::splat(100.),
            ..Default::default()
        },
    ));
    let mut frame = Frame::new(24, 24).unwrap();
    frame.enable_linear();
    let mut tracer = GpuPathTracer::headless(128, 2).unwrap();
    for g in [0., 0.5] {
        scene.instances[0].material.phase_g = g;
        tracer.render_frame(&scene, &camera, &mut frame).unwrap();
        let measured = frame.linear().unwrap().iter().map(|v| v.x).sum::<f32>() / 576.;
        // Midpoint quadrature along the camera ray. For this lamp,
        // area times radiance equals one and projected area scales as 1/r.
        let expected = (0..512)
            .map(|i| {
                let z = 1. - (i as f32 + 0.5) / 256.;
                let r = (1. + z * z).sqrt();
                let phase = (1. - g * g)
                    / (4. * std::f32::consts::PI * (1. + g * g - 2. * g * z / r).powf(1.5));
                sigma * (-sigma * (1. - z + r)).exp() * phase / r.powi(3)
            })
            .sum::<f32>()
            / 256.;
        assert!(
            (measured / expected - 1.).abs() < 0.02,
            "g={g}: {measured} expected {expected}"
        );
    }
}

#[test]
#[ignore = "requires a GPU"]
fn diffuse_square_matches_projected_solid_angle_across_sampling_methods() {
    let (mut scene, camera) = receiver();
    // A large panel covers a substantial fraction of the diffuse hemisphere.
    // Both the direct proposal and scattered rays reach it frequently.
    scene.push(lamp(&scene, 3., Vec3::ONE));
    let mut tracer = GpuPathTracer::headless(256, 0).unwrap();
    let mut frame = Frame::new(24, 24).unwrap();
    frame.enable_linear();
    // Integrate z² / (π (x²+y²+z²)²) over the square at z=4.
    let ratio = 3_f32 / 5.; // half width / hypot(half width, distance)
    let expected = 4. * ratio * ratio.atan() / std::f32::consts::PI;
    for bounces in [0, 1] {
        tracer.bounces = bounces;
        tracer.render_frame(&scene, &camera, &mut frame).unwrap();
        let mean = frame.linear().unwrap().iter().map(|p| p.x).sum::<f32>() / 576.;
        assert!(
            (mean - expected).abs() < 0.004,
            "bounce {bounces}: {mean} expected {expected}"
        );
    }
}

#[test]
#[ignore = "requires a GPU"]
fn specular_paths_keep_their_share_of_mesh_emission() {
    let (mut scene, camera) = receiver();
    let color = vec3(2., 0.5, 0.25);
    scene.instances[0].material = Material {
        metallic: 1.,
        albedo: Vec3::ONE,
        roughness: 0.01,
        ..Material::default()
    };
    scene.push(lamp(&scene, 1., color));
    let mut tracer = GpuPathTracer::headless(32, 0).unwrap();
    let mut frame = Frame::new(16, 16).unwrap();
    frame.enable_linear();
    for bounces in [0, 1] {
        tracer.bounces = bounces;
        tracer.render_frame(&scene, &camera, &mut frame).unwrap();
        let mean = frame.linear().unwrap().iter().copied().sum::<Vec3>() / 256.;
        // A narrow mirror lobe should see the whole emitter once.
        assert!(mean.abs_diff_eq(color, 0.01), "bounce {bounces}: {mean}");
    }
}

// A diffuse plane, reflective sphere and two visible triangular emitters.
// Compare complete images at equal path count, without a spatial denoiser.
#[test]
#[ignore = "requires a GPU"]
fn mesh_sampling_reduces_low_sample_image_error() {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.background = Vec3::ZERO;
    scene.lighting.ambient = Vec3::ZERO;
    scene.push(
        Instance::new(
            geometry::cuboid(vec3(24., 0.1, 24.)).unwrap(),
            Material::srgb([127, 131, 140]),
        )
        .with_transform(Mat4::from_translation(-Vec3::Y * 0.05)),
    );
    scene.push(
        Instance::new(geometry::sphere(0.8, 64, 32).unwrap(), Material::steel())
            .with_transform(Mat4::from_translation(Vec3::Y * 0.8)),
    );
    for (side, emission) in [(-1., vec3(10., 2.2, 0.35)), (1., vec3(0.5, 3.5, 10.))] {
        let vertices = vec![
            vec3(1.35 * side, 0.02, -0.7),
            vec3(1.9 * side, 0.02, 0.65),
            vec3(1.65 * side, 1.95, 0.),
        ];
        scene.push(Instance::new(
            Mesh::new(vertices, vec![[0, 1, 2]]).unwrap(),
            Material {
                emission,
                ..Material::default()
            },
        ));
    }
    let camera = Camera {
        eye: vec3(0., 1.85, 4.),
        target: vec3(0., 0.8, 0.),
        ..Default::default()
    };
    let mut tracer = GpuPathTracer::headless(256, 2).unwrap();
    let mut reference = Frame::new(320, 180).unwrap();
    tracer
        .render_frame(&scene, &camera, &mut reference)
        .unwrap();
    let mut combined = reference.clone();
    let mut baseline = reference.clone();
    tracer.samples = 8;
    tracer.seed = 42;
    tracer.render_frame(&scene, &camera, &mut combined).unwrap();
    // Disable only the mesh proposal and corresponding MIS weights.
    tracer.world.as_mut().unwrap().emitters.count = 0;
    tracer.render_frame(&scene, &camera, &mut baseline).unwrap();
    let error = |image: &Frame| {
        let sum: u64 = reference
            .rgba()
            .iter()
            .zip(image.rgba())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f64 / (320. * 180. * 3.)
    };
    let (a, b) = (error(&combined), error(&baseline));
    eprintln!("Mesh emitters at 8 spp vs 256 spp: RGB MAE {a:.3} with MIS, {b:.3} BSDF only");
    assert!(a < b * 0.65);
}

use super::*;
use crate::{
    Mesh, Projection,
    shading::AreaLight,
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

#[test]
#[ignore = "requires a GPU"]
fn diffuse_disk_matches_projected_solid_angle_and_normalized_spread() {
    let (mut scene, mut camera) = receiver();
    camera.projection = Projection::Orthographic { height: 0.005 };
    scene.lighting.areas.push(AreaLight::ellipse(
        2. * Vec3::Z,
        4. * Vec3::X,
        -4. * Vec3::Y,
        Vec3::ONE,
    ));
    let mut tracer = GpuPathTracer::headless(256, 0).unwrap();
    let mut preview =
        crate::gpu::GpuRenderer::from_device(tracer.device().clone(), tracer.queue().clone())
            .unwrap();
    let mut frame = Frame::new(24, 24).unwrap();
    frame.enable_linear();
    // A unit-radiance disk at distance equal to its radius subtends π/2
    // projected steradians. At 90° or less, the normalized angular profile
    // fits inside the disk. At 0.001° a uniform aperture sample would only
    // land inside the cone about once in 13 billion draws.
    for (degrees, expected) in [(180_f32, 0.5), (90., 1.), (60., 1.), (0.001, 1.)] {
        scene.lighting.areas[0].spread = degrees.to_radians();
        // Preview is deliberately lower order. Compare it to the CPU's
        // quadrature independently of the analytic trace expectation.
        let cpu =
            scene
                .lighting
                .shade_at(&scene.instances[0].material, Vec3::ZERO, Vec3::Z, Vec3::Z);
        preview.render_frame(&scene, &camera, &mut frame).unwrap();
        let gpu = frame.linear().unwrap().iter().copied().sum::<Vec3>() / 576.;
        assert!(
            gpu.abs_diff_eq(cpu, 0.002),
            "{degrees}°: preview {gpu}, CPU {cpu}"
        );
        tracer
            .render_progressive(&scene, &camera, &mut frame)
            .unwrap();
        assert_eq!(tracer.accumulated_samples(), 256);
        let mean = frame.linear().unwrap().iter().copied().sum::<Vec3>() / 576.;
        assert!(
            mean.abs_diff_eq(Vec3::splat(expected), 0.008),
            "{degrees}°: {mean}"
        );
    }
    scene.lighting.areas[0].v *= -1.;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert!(frame.linear().unwrap().iter().all(|&v| v == Vec3::ZERO));
    scene.lighting.areas[0].two_sided = true;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    let mean = frame.linear().unwrap().iter().copied().sum::<Vec3>() / 576.;
    assert!(mean.abs_diff_eq(Vec3::ONE, 0.008), "{mean}");
    // The narrow cone now intersects the enclosing square but misses the
    // actual disk. Reject those draws without resampling or renormalization.
    scene.lighting.areas[0].center += vec3(1.7, 1.7, 0.);
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert!(frame.linear().unwrap().iter().all(|&v| v == Vec3::ZERO));
    scene.lighting.areas[0].shape = crate::shading::AreaShape::Rectangle;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    let mean = frame.linear().unwrap().iter().copied().sum::<Vec3>() / 576.;
    assert!(mean.abs_diff_eq(Vec3::ONE, 0.008), "{mean}");
}

#[test]
#[ignore = "requires a GPU"]
fn skew_ellipse_in_homogeneous_glass_matches_single_scattering() {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::ZERO;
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
    let camera = Camera {
        eye: 3. * Vec3::Z,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.005 },
        ..Camera::default()
    };
    let card = AreaLight::ellipse(
        0.55 * Vec3::X,
        1.6 * Vec3::Z,
        3. * Vec3::Y + 0.4 * Vec3::Z,
        Vec3::ONE,
    )
    .with_spread(120_f32.to_radians());
    scene.lighting.areas.push(card);
    // Entry plus a single volume collision. The broad aperture makes both
    // phase samples and direct samples significant contributors.
    let mut frame = Frame::new(24, 24).unwrap();
    frame.enable_linear();
    let mut tracer = GpuPathTracer::headless(256, 2).unwrap();
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    let mean = frame.linear().unwrap().iter().copied().sum::<Vec3>() / 576.;

    // Independent midpoint integration over the camera segment and the
    // emitter's skewed bounding parallelogram, masking the unit disk.
    let n = 96;
    let step = 1. / n as f64;
    let mut expected = 0.;
    let angle = std::f64::consts::PI / 3.;
    for i in 0..n {
        let a = (i as f64 + 0.5) * step - 0.5;
        for j in 0..n {
            let b = (j as f64 + 0.5) * step - 0.5;
            if a * a + b * b > 0.25 {
                continue;
            }
            for k in 0..n {
                let z = 1. - 2. * (k as f64 + 0.5) * step;
                let radial = (3. * b).hypot(1.6 * a + 0.4 * b - z);
                let r = radial.hypot(0.55);
                let gain = (angle.tan() - radial / 0.55).max(0.) / (angle.tan() - angle);
                expected += gain * (-0.4 * (1. - z + r)).exp() * 0.55 / r.powi(3);
            }
        }
    }
    expected *= 0.4 * 2. * 1.6 * 3. * step.powi(3) / (4. * std::f64::consts::PI);
    assert!(
        mean.abs_diff_eq(Vec3::splat(expected as f32), 0.02 * expected as f32),
        "{mean} expected {expected}"
    );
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

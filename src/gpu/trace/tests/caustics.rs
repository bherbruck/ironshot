use super::*;
use crate::{
    DirectionalLight, PathTracer, Projection,
    shading::AreaLight,
    trace::{
        Caustics,
        passes::{LightGroups, LightPass, LightSource},
    },
};
use glam::vec3;
use std::f32::consts::{LN_2, PI};

const MAP: Caustics = Caustics {
    photons: 4096,
    radius: 0.18,
    max_interfaces: 8,
};

// Look straight down from the gap between glass and receiver. Camera
// rays never have to cross the glass to see the focused light.
fn bench(height: f32) -> (Scene, Camera) {
    let (mut scene, mut camera) = panel_scene();
    camera.eye = Vec3::Z * 0.25;
    camera.projection = Projection::Orthographic { height };
    scene.lighting.background = Vec3::ZERO;
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(Vec3::Z, Vec3::ONE));
    scene.instances[0].transform = Mat4::from_scale(Vec3::splat(5.));
    scene.instances[0].material = Material {
        base_ior: 1.,
        albedo: Vec3::ONE,
        roughness: 1.,
        ..Material::default()
    };
    scene.push(
        Instance::new(
            geometry::cuboid(vec3(2., 2., 0.5)).unwrap(),
            Material {
                base_ior: 1.,
                roughness: 0.,
                ..Material::glass()
            },
        )
        .with_transform(Mat4::from_translation(1.5 * Vec3::Z)),
    );
    (scene, camera)
}

fn film(size: u32) -> Frame {
    let mut frame = Frame::new(size, size).unwrap();
    frame.enable_linear();
    frame
}

fn mean(frame: &Frame) -> Vec3 {
    let rgb = frame.linear().unwrap();
    assert!(rgb.iter().all(|p| p.is_finite() && p.min_element() >= 0.));
    rgb.iter().copied().sum::<Vec3>() / rgb.len() as f32
}

#[test]
#[ignore = "requires a GPU"]
fn filtered_glass_exit_does_not_resample_the_photon_sun() {
    let (mut scene, camera) = bench(0.04);
    scene.instances[1].material.base_ior = 1.5;
    // Keep physical secondary interreflection negligible. A filtered
    // camera path through both boundaries can otherwise see the sun again.
    scene.instances[0].material.albedo = Vec3::splat(0.05);
    let mut frame = film(12);
    let mut gpu = GpuPathTracer::headless(64, 2).unwrap();
    gpu.glossy_filter = 1.;
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    let backward = mean(&frame).y;
    assert!(backward > 0.001, "expected filtered sun, got {backward}");
    gpu.caustics = Some(MAP);
    gpu.bounces = 0;
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    let forward = mean(&frame).y;
    assert!(forward > 0.008);
    gpu.bounces = 2;
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    let combined = mean(&frame).y;
    assert!(
        (combined / forward - 1.).abs() < 0.035,
        "forward {forward}, filtered camera {backward}, combined {combined}"
    );
}

#[test]
#[ignore = "requires a GPU"]
fn upstream_grid_filters_photons_and_invalidates_map() {
    use crate::trace::{VolumeGrid, VolumeMedium};
    let (scene, camera) = bench(0.5);
    let cloud = VolumeGrid::from_fn(
        vec3(-2., -2., 20.),
        vec3(2., 2., 21.),
        [1; 3],
        VolumeMedium {
            absorption: Vec3::X * LN_2,
            scattering: LN_2,
            ..Default::default()
        },
        |_| 1.,
    )
    .unwrap();
    let mut gpu = GpuPathTracer::headless(1, 0).unwrap();
    gpu.caustics = Some(Caustics {
        photons: 65537,
        radius: 0.,
        ..MAP
    });
    let mut frame = film(12);
    gpu.render_progressive(&scene, &camera, &mut frame).unwrap();
    let clear = mean(&frame);
    assert!(clear.min_element() > 0.25);
    assert_eq!(gpu.caustic_launches(), 65537);
    gpu.set_volumes(&[cloud]).unwrap();
    gpu.render_progressive(&scene, &camera, &mut frame).unwrap();
    assert_eq!(gpu.accumulated_samples(), 1);
    let ratio = mean(&frame) / clear;
    assert!(ratio.abs_diff_eq(vec3(0.25, 0.5, 0.5), 0.005), "{ratio:?}");
}

#[test]
#[ignore = "requires a GPU"]
fn integrated_slab_power_and_light_groups_follow_moving_glass() {
    // Exercise hardware queries when available, otherwise the portable path.
    let mut gpu = GpuPathTracer::headless_with_ray_query(4, 0).unwrap();
    let (mut scene, camera) = bench(3.5);
    scene.instances[1].material.absorption = Vec3::X * (2. * LN_2);
    scene.lighting.lights = vec![
        DirectionalLight::new(Vec3::Z, Vec3::X),
        DirectionalLight::new(Vec3::Z, Vec3::Y + Vec3::Z),
    ];
    let mut groups = LightGroups::default();
    groups.assign("Red", LightSource::Directional(0)).unwrap();
    groups.assign("Cyan", LightSource::Directional(1)).unwrap();
    let mut frame = film(64);
    let pitch = 3.5 / frame.width() as f32;
    for (offset, photons) in [(-0.4, 2048), (0.4, 4096)] {
        scene.instances[1].transform = Mat4::from_translation(vec3(offset, 0., 1.5));
        gpu.caustics = Some(Caustics { photons, ..MAP });
        let passes = gpu
            .render_lighting(&scene, &camera, &mut frame, Some(&groups))
            .unwrap();
        assert_eq!(gpu.caustic_launches(), photons);
        let mut total = Vec3::ZERO;
        let mut moment = 0.;
        for (i, pixel) in passes.pixels().iter().enumerate() {
            let beauty = frame.linear().unwrap()[i];
            let channels = passes.group_pixel(i);
            assert!(channels[1].abs_diff_eq(beauty * Vec3::X, 1e-4));
            assert!(channels[2].abs_diff_eq(beauty * (Vec3::Y + Vec3::Z), 1e-4));
            let indirect = pixel[LightPass::DiffuseIndirect];
            assert!((pixel[LightPass::DiffuseDirect] + indirect).abs_diff_eq(beauty, 1e-4));
            let x = (i % frame.width() as usize) as f32 + 0.5;
            total += indirect;
            moment += (x * pitch - 1.75) * indirect.y;
        }
        // Unit Lambertian response divides irradiance by π. Integrate the
        // complete kernel footprint, including its tail outside the shadow.
        // Four square units transmit half the red over a 0.5-unit glass path.
        let flux = total * (PI * pitch * pitch);
        let center = moment / total.y;
        assert!(
            (flux / vec3(2., 4., 4.)).abs_diff_eq(Vec3::ONE, 0.08),
            "flux {flux:?}"
        );
        assert!(
            (center - offset).abs() < 0.05,
            "centroid {center} vs {offset}"
        );
    }
}

#[test]
#[ignore = "requires a GPU"]
fn progressive_focus_tracks_material_transform_and_kernel_edits() {
    let (mut scene, camera) = bench(0.005);
    scene.instances[1].mesh = geometry::sphere(1., 32, 16).unwrap().into();
    let mut gpu = GpuPathTracer::headless(2, 0).unwrap();
    gpu.seed = 13;
    assert!(gpu.caustics.is_none());
    let mut frame = film(4);
    let mut step = |gpu: &mut GpuPathTracer, scene: &Scene, count| {
        gpu.render_progressive(scene, &camera, &mut frame).unwrap();
        assert_eq!(gpu.accumulated_samples(), count);
        assert!(frame.ids().iter().all(|&id| id == scene.instances[0].id));
        mean(&frame).y
    };
    assert!(step(&mut gpu, &scene, 2) < 1e-5);
    gpu.caustics = Some(MAP);
    let flat = step(&mut gpu, &scene, 2);
    assert!((flat * PI - 1.).abs() < 0.35, "index-matched sphere {flat}");
    scene.instances[1].material.base_ior = 1.5;
    let focused = step(&mut gpu, &scene, 2);
    assert!(focused > 5. * flat, "focused {focused} vs flat {flat}");
    let mut cpu = film(4);
    PathTracer {
        samples: 2,
        bounces: 0,
        seed: 13,
    }
    .prepare(&scene)
    .with_caustics(MAP)
    .render(&camera, &mut cpu);
    let reference = mean(&cpu).y;
    assert!(
        (focused / reference - 1.).abs() < 0.2,
        "GPU {focused} vs CPU {reference}"
    );
    step(&mut gpu, &scene, 4);
    gpu.caustics = Some(Caustics {
        radius: 0.45,
        ..MAP
    });
    let wider = step(&mut gpu, &scene, 2);
    assert!(
        wider > flat && wider < 0.8 * focused,
        "wider {wider} vs focused {focused}"
    );
    assert!((gpu.caustic_radius().unwrap() - 0.45).abs() < 1e-5);
    // Move the focus out of the crop while keeping it in geometric shadow.
    scene.instances[1].transform = Mat4::from_translation(vec3(0.8, 0., 1.5));
    let shifted = step(&mut gpu, &scene, 2);
    assert!(shifted < 0.5 * wider, "shifted {shifted} vs wider {wider}");
    gpu.caustics = None;
    assert!(step(&mut gpu, &scene, 2) < 1e-5);
    assert_eq!(gpu.caustic_launches(), 0);
}

#[test]
#[ignore = "requires a GPU"]
fn blocked_photons_do_not_leak_between_nearby_receivers() {
    let (mut scene, camera) = bench(0.005);
    let mut gpu = GpuPathTracer::headless(2, 0).unwrap();
    gpu.caustics = Some(Caustics { radius: 0.3, ..MAP });
    let mut frame = film(4);
    let panel = |size: f32, height: f32| {
        Instance::new(scene.instances[0].mesh.clone(), scene.instances[0].material).with_transform(
            Mat4::from_translation(Vec3::Z * height) * Mat4::from_scale(vec3(size, size, 1.)),
        )
    };
    let hood = panel(0.10, 3.);
    let patch = panel(0.08, 0.01);
    scene.push(hood);
    // The hood blocks central photons but the floor kernel still sees
    // nearby deposits. The patch is closer than the depth rejection limit
    // and has the same normal, so only receiver identity prevents a leak.
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(mean(&frame).x > 0.12);
    let id = scene.push(patch);
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(frame.ids().iter().all(|&hit| hit == id));
    assert!(mean(&frame).max_element() < 1e-5);
    scene.instances.pop();
    scene.instances[2].transform =
        Mat4::from_translation(Vec3::Z * 3.) * Mat4::from_scale(Vec3::splat(2.));
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(mean(&frame).max_element() < 1e-5);
}

#[test]
#[ignore = "requires a GPU"]
fn camera_paths_do_not_count_refracted_panels_twice() {
    let mut gpu = GpuPathTracer::headless(64, 0).unwrap();
    let mut frame = film(6);
    // Projected solid angle divided by π of a square at distance four.
    // The slab is index matched and every ray to the panel crosses it.
    let ratio = 1.5 / 1.5_f32.hypot(4.);
    let expected = 4. * ratio * ratio.atan() / PI;
    for mesh in [false, true] {
        let (mut scene, camera) = bench(0.005);
        scene.lighting.lights.clear();
        let card = AreaLight::new(4. * Vec3::Z, 3. * Vec3::X, -3. * Vec3::Y, Vec3::ONE);
        if mesh {
            let lamp = Instance::new(
                scene.instances[0].mesh.clone(),
                Material {
                    emission: Vec3::ONE,
                    albedo: Vec3::ZERO,
                    base_ior: 1.,
                    ..Material::default()
                },
            )
            .with_transform(
                Mat4::from_translation(card.center) * Mat4::from_scale(Vec3::splat(1.5)),
            );
            scene.push(lamp);
        } else {
            scene.lighting.areas.push(card);
        }
        let mut render = |gpu: &mut GpuPathTracer, bounces| {
            gpu.bounces = bounces;
            gpu.render_frame(&scene, &camera, &mut frame).unwrap();
            mean(&frame).y
        };
        gpu.caustics = None;
        // Verify that this setup actually exercises the competing camera
        // path through the two interfaces, with no direct light leakage.
        assert!(render(&mut gpu, 0) < 1e-5);
        let backward = render(&mut gpu, 3);
        assert!(
            (backward / expected - 1.).abs() < 0.25,
            "mesh {mesh}, camera {backward} vs {expected}"
        );

        gpu.caustics = Some(Caustics {
            photons: 8192,
            radius: 0.4,
            ..MAP
        });
        let forward = render(&mut gpu, 0);
        assert!(
            (forward / expected - 1.).abs() < 0.22,
            "mesh {mesh}, photons {forward} vs {expected}"
        );
        // At two bounces the terminal visibility ray reaches the source.
        // At three, the integrator processes a regular path intersection.
        for bounces in [2, 3] {
            let combined = render(&mut gpu, bounces);
            assert!(
                (combined / forward - 1.).abs() < 0.05,
                "mesh {mesh}, bounces {bounces}, combined {combined} vs photons {forward}"
            );
        }
    }
}

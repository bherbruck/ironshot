#![cfg(all(feature = "gpu", not(target_arch = "wasm32")))]

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, Mesh, Projection, Renderer, Scene,
    glam::{Vec3, vec3},
    gpu::trace::GpuPathTracer,
    trace::{
        Phase, VolumeGrid, VolumeMedium, Voxel,
        passes::{LightGroups, LightPass, LightSource},
    },
};

fn stage() -> (Scene, Camera, Frame) {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::ZERO;
    let camera = Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.1 },
        ..Default::default()
    };
    let mut frame = Frame::new(9, 7).unwrap();
    frame.enable_linear();
    (scene, camera, frame)
}

fn mean(frame: &Frame) -> Vec3 {
    let pixels = frame.linear().unwrap();
    pixels.iter().sum::<Vec3>() / pixels.len() as f32
}

fn near(value: Vec3, expected: Vec3, tolerance: f32) {
    assert!(
        value.abs_diff_eq(expected, tolerance),
        "{value} vs {expected} ±{tolerance}"
    );
}

#[test]
#[ignore = "requires a GPU"]
fn overlapping_grids_integrate_emission_at_every_boundary_and_preserve_alpha() {
    let (mut scene, camera, mut frame) = stage();
    let background = vec3(0.2, 0.4, 0.8);
    scene.lighting.background = background;
    let absorption = vec3(0.25, 0.6, 1.);
    let extra = vec3(0.5, 0.1, 0.2);
    let source = vec3(0.28, 0.4, 0.14);
    let grids = [
        VolumeGrid::from_fn(
            -Vec3::ONE,
            Vec3::ONE,
            [3, 2, 2],
            VolumeMedium {
                absorption,
                ..Default::default()
            },
            |p| if p.z > 0. { 0.5 } else { 1.5 },
        )
        .unwrap(),
        VolumeGrid::from_fn(
            vec3(-1., -1., 0.),
            Vec3::ONE,
            [1, 3, 7],
            VolumeMedium {
                absorption: extra,
                ..Default::default()
            },
            |_| 1.,
        )
        .unwrap(),
        VolumeGrid::from_fn(
            -Vec3::ONE,
            Vec3::ONE,
            [1, 1, 5],
            VolumeMedium::default(),
            |_| Voxel {
                density: 0.,
                emission: source,
            },
        )
        .unwrap(),
    ];
    let front = absorption * 0.5 + extra;
    let rear = absorption * 1.5;
    let t = (-(front + rear)).exp();
    let integral = |s: Vec3| (Vec3::ONE - (-s).exp()) / s;
    let emission = source * (integral(front) + (-front).exp() * integral(rear));
    let mut groups = LightGroups::default();
    groups.assign("Gas", LightSource::Environment).unwrap();
    groups.assign("Backdrop", LightSource::Background).unwrap();
    let mut gpu = GpuPathTracer::headless(2, 0).unwrap();
    gpu.set_volumes(&grids).unwrap();
    let passes = gpu
        .render_lighting(&scene, &camera, &mut frame, Some(&groups))
        .unwrap();
    for (i, pixel) in passes.pixels().iter().enumerate() {
        near(pixel[LightPass::Emission], emission, 2e-5);
        near(pixel[LightPass::Environment], background * t, 2e-5);
        near(passes.group_pixel(i)[1], emission, 2e-5);
        near(passes.group_pixel(i)[2], background * t, 2e-5);
        near(pixel.beauty(), emission + background * t, 2e-5);
    }
    assert!(frame.ids().iter().all(|&id| id == 0));
    near(mean(&frame), emission + background * t, 2e-5);
    gpu.set_volumes(&grids.clone()).unwrap();
    assert_eq!(gpu.accumulated_samples(), 2);
    gpu.transparent = true;
    gpu.samples = 1;
    let alpha = 1. - t.dot(vec3(0.2126, 0.7152, 0.0722));
    let layers = gpu
        .render_lighting(&scene, &camera, &mut frame, None)
        .unwrap();
    near(mean(&frame), emission / alpha, 2e-5);
    near(layers.pixels()[0].beauty(), emission / alpha, 2e-5);
    gpu.render_progressive(&scene, &camera, &mut frame).unwrap();
    near(mean(&frame), emission / alpha, 0.001);
    assert!(frame.rgba()[3].abs_diff((alpha * 255.).round() as u8) <= 1);
    // A density-free emitter has additive radiance and no extinction.
    gpu.samples = 4;
    gpu.set_volumes(&grids[2..]).unwrap();
    let layers = gpu
        .render_lighting(&scene, &camera, &mut frame, None)
        .unwrap();
    assert_eq!(frame.rgba()[3], 0);
    near(mean(&frame), source * 2., 2e-5);
    near(layers.pixels()[0].beauty(), source * 2., 2e-5);
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    near(mean(&frame), source * 2., 0.001);
    gpu.set_volumes(&[]).unwrap();
    assert_eq!(gpu.accumulated_samples(), 0);
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    assert_eq!(frame.rgba()[3], 0);
    assert!(gpu.set_volumes(&vec![grids[0].clone(); 9]).is_err());
}

#[test]
#[ignore = "requires a GPU"]
fn forward_light_matches_single_scattering_and_bounces_add_indirect_energy() {
    let (mut scene, camera, mut frame) = stage();
    let radiance = vec3(1., 2., 3.);
    scene.lighting.lights = vec![DirectionalLight::new(-Vec3::Z, radiance)];
    let phases = [Phase::HenyeyGreenstein(0.35), Phase::Rayleigh];
    let absorption = vec3(0.12, 0.05, 0.09);
    let grids = phases.map(|phase| {
        VolumeGrid::from_fn(
            -Vec3::ONE,
            Vec3::ONE,
            [3, 4, 9],
            VolumeMedium {
                absorption,
                scattering: 0.25,
                phase,
            },
            |_| 1.,
        )
        .unwrap()
    });
    // Both camera and light rays travel along -Z. Their total distance
    // in the medium is exactly two, regardless of the sampled collision.
    let phase_weight = 0.5 * (phases[0].pdf(1.) + phases[1].pdf(1.));
    let expected = radiance * phase_weight * (-4. * absorption - Vec3::ONE).exp();
    let mut groups = LightGroups::default();
    groups.assign("Beam", LightSource::Directional(0)).unwrap();
    let mut gpu = GpuPathTracer::headless(128, 0).unwrap();
    gpu.set_volumes(&grids).unwrap();
    let direct = gpu
        .render_lighting(&scene, &camera, &mut frame, Some(&groups))
        .unwrap();
    near(mean(&frame), expected, 0.006);
    for (i, pixel) in direct.pixels().iter().enumerate() {
        near(pixel[LightPass::VolumeDirect], pixel.beauty(), 1e-5);
        near(pixel[LightPass::VolumeIndirect], Vec3::ZERO, 1e-6);
        near(direct.group_pixel(i)[1], pixel.beauty(), 1e-5);
    }
    gpu.bounces = 3;
    let full = gpu
        .render_lighting(&scene, &camera, &mut frame, Some(&groups))
        .unwrap();
    let mut bounced = Vec3::ZERO;
    for (i, pixel) in full.pixels().iter().enumerate() {
        near(pixel.beauty(), frame.linear().unwrap()[i], 1e-5);
        near(full.group_pixel(i)[1], pixel.beauty(), 1e-5);
        bounced += pixel[LightPass::VolumeIndirect];
    }
    assert!(bounced.min_element() > 0.05, "indirect sum {bounced}");
    assert!(mean(&frame).cmpgt(expected).all());
}

#[test]
#[ignore = "requires a GPU, requests experimental ray queries"]
fn absorbing_grid_only_in_the_shadow_path_dims_surface_radiance() {
    let (mut scene, camera, mut frame) = stage();
    scene.lighting.lights = vec![DirectionalLight::new(
        (Vec3::X + Vec3::Z).normalize(),
        Vec3::ONE,
    )];
    let wall = Mesh::new(
        vec![
            vec3(-2., -2., 0.),
            vec3(2., -2., 0.),
            vec3(2., 2., 0.),
            vec3(-2., 2., 0.),
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    )
    .unwrap();
    scene.push(Instance::new(wall, Material::default()));
    let mut gpu = GpuPathTracer::headless_with_ray_query(8, 0).unwrap();
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    let full = mean(&frame);
    assert!(full.min_element() > 0.01);
    let absorption = vec3(3., 1., 0.25);
    let blocker = VolumeGrid::from_fn(
        vec3(0.1, -1., 0.),
        vec3(0.8, 1., 1.),
        [7, 2, 5],
        VolumeMedium {
            absorption,
            ..Default::default()
        },
        |_| 1.,
    )
    .unwrap();
    gpu.set_volumes(&[blocker]).unwrap();
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    let expected = full * (-absorption * (0.7 * std::f32::consts::SQRT_2)).exp();
    near(mean(&frame), expected, 0.001);
}

#[test]
#[ignore = "requires a GPU"]
fn camera_inside_a_grid_respects_both_clip_planes_and_half_open_sides() {
    let (mut scene, mut camera, mut frame) = stage();
    scene.lighting.background = Vec3::ONE;
    camera.near = 0.25;
    camera.far = 1.5;
    let absorption = vec3(0.25, 0.5, 1.);
    let box_grid = VolumeGrid::from_fn(
        vec3(-1., -1., -4.),
        vec3(1., 1., 4.),
        [8, 7, 32],
        VolumeMedium {
            absorption,
            ..Default::default()
        },
        |_| 1.,
    )
    .unwrap();
    let mut gpu = GpuPathTracer::headless(2, 0).unwrap();
    gpu.set_volumes(&[box_grid]).unwrap();
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    near(mean(&frame), (-1.25 * absorption).exp(), 0.001);
    camera.eye.x = 1.5;
    camera.target.x = 1.5;
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    near(mean(&frame), Vec3::ONE, 1e-5);
}

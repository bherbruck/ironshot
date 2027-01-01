#![cfg(all(feature = "gpu", not(target_arch = "wasm32")))]

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, Mesh, PathTracer, Projection, Renderer,
    Scene,
    geometry::{StrandOptions, StrandPoint, StrandProfile, cuboid, strands},
    glam::{Mat4, Vec2, Vec3, vec3},
    gpu::trace::GpuPathTracer,
    hair::{Fiber, FiberError},
    shading::{AlphaMode, AreaLight, Hdri},
    trace::passes::{LightGroups, LightPass, LightSource},
};

fn fixture(profile: StrandProfile, neighbour: bool) -> (Scene, Camera) {
    let guide = |z| {
        [-0.5, 0.5].map(|y| StrandPoint {
            position: vec3(0., y, z),
            radius: 0.1,
        })
    };
    let guides = [guide(0.), guide(-0.65)];
    let paths = guides.each_ref().map(|g| g.as_slice());
    let mesh = strands(
        &paths[..1 + usize::from(neighbour)],
        StrandOptions {
            profile,
            steps: 1,
            ..Default::default()
        },
    )
    .unwrap();
    // Simulate a mesh exchange that retained sections but dropped face
    // labels and normals, and packed triangles in a different order.
    let mesh = Mesh::new(
        mesh.positions().to_vec(),
        mesh.indices().iter().rev().copied().collect(),
    )
    .unwrap()
    .with_uvs(mesh.uvs().unwrap().to_vec())
    .unwrap();
    let mut scene = Scene::default();
    scene.lighting.lights = vec![
        DirectionalLight::new(Vec3::Z, Vec3::X),
        DirectionalLight::new(-Vec3::Z, Vec3::Y),
    ];
    scene.lighting.ambient = Vec3::ZERO;
    scene.push(Instance::new(mesh, Material::default()));
    let camera = Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.00001 },
        ..Default::default()
    };
    (scene, camera)
}

fn reference(scene: &Scene, camera: &Camera, fiber: Fiber) -> Vec3 {
    let tracer = PathTracer {
        samples: 8,
        bounces: 0,
        seed: 2,
    };
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    tracer
        .prepare(scene)
        .with_fiber(0, fiber)
        .unwrap()
        .render(camera, &mut frame);
    frame.linear().unwrap()[0]
}

#[test]
fn imported_tube_identity_follows_uv_rows_without_face_labels() {
    let model = Fiber::default();
    let kernel = model.scattering(Vec3::Y, Vec3::Z, 0.).unwrap();
    let front = kernel.evaluate(Vec3::Z).value * Vec3::X;
    let back = kernel.evaluate(-Vec3::Z).value * Vec3::Y;
    assert!(front.x > 0. && back.y > 0.);
    for neighbour in [false, true] {
        let (scene, camera) = fixture(StrandProfile::Tube { sides: 12 }, neighbour);
        let expected = if neighbour { front } else { front + back };
        let pixel = reference(&scene, &camera, model);
        assert!(pixel.abs_diff_eq(expected, 0.0002), "{pixel} vs {expected}");
    }
}

// The source is just a quarter diameter behind the tube. Measuring
// the competing PDF from the exit instead of the entrance changes its
// squared-distance factor by 25x on the central ray.
fn close_light(mesh_light: bool) -> (Scene, Camera, Fiber, Vec3) {
    let (mut scene, camera) = fixture(StrandProfile::Tube { sides: 12 }, false);
    scene.lighting.lights.clear();
    let card = AreaLight::new(-Vec3::Z * 0.15, Vec3::X * 0.14, Vec3::Y * 0.14, Vec3::ONE);
    let model = Fiber {
        absorption: Vec3::ZERO,
        tilt: 0.,
        ..Default::default()
    };
    let kernel = model.scattering(Vec3::Y, Vec3::Z, 0.).unwrap();
    let mut integral = Vec3::ZERO;
    for y in 0..64 {
        for x in 0..64 {
            let uv = (Vec2::new(x as f32, y as f32) + 0.5) / 64.;
            let (dir, _, radiance, pdf) = card.sample(Vec3::Z * 0.1, uv).unwrap();
            integral += kernel.evaluate(dir).value * radiance / pdf;
        }
    }
    if mesh_light {
        let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y].map(|uv| card.point(uv));
        let quad = Mesh::new(corners.to_vec(), vec![[0, 1, 2], [0, 2, 3]]).unwrap();
        scene.push(Instance::new(
            quad,
            Material {
                albedo: Vec3::ZERO,
                base_ior: 1.,
                emission: card.radiance,
                ..Default::default()
            },
        ));
    } else {
        scene.lighting.areas.push(card);
    }
    (scene, camera, model, integral / 4096.)
}

fn compare_integral(frame: &Frame, expected: Vec3) {
    let samples = frame.linear().unwrap();
    let mean = samples.iter().sum::<Vec3>() / samples.len() as f32;
    assert!(mean.abs_diff_eq(expected, 0.02), "{mean} vs {expected}");
}

#[test]
fn cpu_close_lights_agree_with_integrated_fibre_response() {
    let tracer = PathTracer {
        samples: 256,
        bounces: 1,
        seed: 37,
    };
    let mut frame = Frame::new(6, 5).unwrap();
    frame.enable_linear();
    for mesh_light in [false, true] {
        let (scene, camera, model, expected) = close_light(mesh_light);
        tracer
            .prepare(&scene)
            .with_fiber(0, model)
            .unwrap()
            .render(&camera, &mut frame);
        compare_integral(&frame, expected);
    }
}

fn direct(gpu: &mut GpuPathTracer) {
    let model = Fiber::default();
    let mut frame = Frame::new(1, 1).unwrap();
    let mut groups = LightGroups::default();
    groups.assign("Front", LightSource::Directional(0)).unwrap();
    groups.assign("Rear", LightSource::Directional(1)).unwrap();
    for profile in [
        StrandProfile::Tube { sides: 12 },
        StrandProfile::Ribbon {
            columns: 3,
            crown: 0.,
        },
    ] {
        for neighbour in [false, true] {
            let (mut scene, mut camera) = fixture(profile, neighbour);
            gpu.set_fiber(&scene, 0, model).unwrap();
            let layers = gpu
                .render_lighting(&scene, &camera, &mut frame, Some(&groups))
                .unwrap();
            let color = frame.linear().unwrap()[0];
            let expected = reference(&scene, &camera, model);
            assert!(color.abs_diff_eq(expected, 0.003), "{color} vs {expected}");
            assert_eq!(color.y == 0., neighbour);
            let pixel = layers.pixels()[0];
            assert!(pixel.beauty().abs_diff_eq(color, 1e-5));
            let [_, front, rear] = layers.group_pixel(0) else {
                panic!("missing groups")
            };
            assert!(front.abs_diff_eq(color * Vec3::X, 1e-5));
            assert!(rear.abs_diff_eq(color * Vec3::Y, 1e-5));
            assert!(pixel[LightPass::GlossyDirect].abs_diff_eq(*front, 1e-5));
            assert!(pixel[LightPass::TransmissionDirect].abs_diff_eq(*rear, 1e-5));

            // Shift off-centre and mirror the geometry to exercise signed
            // impact, vertex permutation and transformed longitudinal tilt.
            if !neighbour {
                scene.instances[0].transform =
                    Mat4::from_rotation_z(0.47) * Mat4::from_scale(vec3(-1.2, 1.4, 0.7));
                scene.lighting.lights[0].direction = vec3(-0.3, 0.2, 1.).normalize();
                camera.eye.x = 0.034;
                camera.target.x = 0.034;
                let expected = reference(&scene, &camera, model);
                gpu.render_frame(&scene, &camera, &mut frame).unwrap();
                let color = frame.linear().unwrap()[0];
                assert!(color.abs_diff_eq(expected, 0.004), "{color} vs {expected}");
            }
        }
    }
}

#[test]
#[ignore = "requires a GPU"]
fn front_and_rear_lighting_match_cpu_and_retain_neighbour_shadows() {
    direct(&mut GpuPathTracer::headless(8, 0).unwrap());
}

#[test]
#[ignore = "requires a GPU, requests experimental ray queries"]
fn query_or_fallback_uses_the_same_strand_frames() {
    direct(&mut GpuPathTracer::headless_with_ray_query(8, 0).unwrap());
}

#[test]
#[ignore = "requires a GPU"]
fn clear_fibres_conserve_environment_energy_and_reconstruct_groups() {
    let (mut scene, camera) = fixture(StrandProfile::Tube { sides: 6 }, false);
    scene.lighting.lights.clear();
    let sky = vec3(1., 0.6, 0.2);
    let clear = Fiber {
        absorption: Vec3::ZERO,
        ..Default::default()
    };
    let mut gpu = GpuPathTracer::headless(128, 2).unwrap();
    gpu.set_fiber(&scene, 0, clear).unwrap();
    let mut groups = LightGroups::default();
    groups.assign("Sky", LightSource::Environment).unwrap();
    let mut frame = Frame::new(9, 7).unwrap();
    for sampled in [false, true] {
        if sampled {
            scene.lighting.ambient = Vec3::ZERO;
            scene.lighting.hdri = Some(Hdri::new(4, 2, vec![sky; 8]).unwrap().into());
        } else {
            scene.lighting.ambient = sky;
        }
        let layers = gpu
            .render_lighting(&scene, &camera, &mut frame, Some(&groups))
            .unwrap();
        let mut mean = Vec3::ZERO;
        let mut transmitted = 0.;
        for (i, pixel) in layers.pixels().iter().enumerate() {
            let color = frame.linear().unwrap()[i];
            mean += color;
            assert!(pixel.beauty().abs_diff_eq(color, 1e-4));
            assert!(layers.group_pixel(i)[1].abs_diff_eq(color, 1e-4));
            transmitted += pixel[LightPass::TransmissionDirect].x;
        }
        let count = layers.pixels().len() as f32;
        mean /= count;
        assert!(
            mean.abs_diff_eq(sky, if sampled { 0.025 } else { 0.001 }),
            "{mean}"
        );
        assert!(transmitted > 0.75 * count);
    }

    // Light reaching the fibre via a diffuse wall belongs to the original
    // source group and the first encounter's transmission-indirect plate.
    scene.lighting.hdri = None;
    scene.lighting.lights.push(DirectionalLight::new(
        (Vec3::X + Vec3::Z).normalize(),
        Vec3::ONE,
    ));
    groups.assign("Key", LightSource::Directional(0)).unwrap();
    scene.push(
        Instance::new(
            cuboid(vec3(2., 2., 0.1)).unwrap(),
            Material {
                albedo: Vec3::splat(0.8),
                ..Default::default()
            },
        )
        .with_transform(Mat4::from_translation(-0.5 * Vec3::Z)),
    );
    let layers = gpu
        .render_lighting(&scene, &camera, &mut frame, Some(&groups))
        .unwrap();
    let mut indirect = 0.;
    for (i, pixel) in layers.pixels().iter().enumerate() {
        let color = frame.linear().unwrap()[i];
        assert!(pixel.beauty().abs_diff_eq(color, 1e-4));
        assert!(layers.group_pixel(i)[2].abs_diff_eq(color, 1e-4));
        indirect += pixel[LightPass::TransmissionIndirect].x;
    }
    assert!(indirect > 0.05 * layers.pixels().len() as f32);

    for mesh_light in [false, true] {
        let (scene, camera, model, expected) = close_light(mesh_light);
        gpu.set_fiber(&scene, 0, model).unwrap();
        gpu.render_frame(&scene, &camera, &mut frame).unwrap();
        compare_integral(&frame, expected);
    }
}

#[test]
#[ignore = "requires a GPU"]
fn changing_the_kernel_invalidates_accumulation_and_retains_alpha() {
    let (mut scene, camera) = fixture(
        StrandProfile::Ribbon {
            columns: 2,
            crown: 0.,
        },
        false,
    );
    scene.instances[0].material.alpha_mode = AlphaMode::Blend;
    scene.instances[0].material.opacity = 0.5;
    let mut gpu = GpuPathTracer::headless(32, 0).unwrap();
    gpu.transparent = true;
    let mut frame = Frame::new(8, 8).unwrap();
    let model = Fiber::default();
    assert_eq!(gpu.set_fiber(&scene, 1, model), Err(FiberError::Instance));
    gpu.set_fiber(&scene, 0, model).unwrap();
    gpu.render_progressive(&scene, &camera, &mut frame).unwrap();
    let alpha = frame
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| f32::from(p[3]))
        .sum::<f32>()
        / 64.;
    assert!((112.0..144.).contains(&alpha), "{alpha}");
    gpu.set_fiber(&scene, 0, model).unwrap();
    assert_eq!(gpu.accumulated_samples(), 32);
    gpu.set_fiber(&scene, 0, Fiber::melanin(1., 0.)).unwrap();
    assert_eq!(gpu.accumulated_samples(), 0);
    gpu.render_progressive(&scene, &camera, &mut frame).unwrap();
    gpu.clear_fibers();
    assert_eq!(gpu.accumulated_samples(), 0);
    scene.instances[0].material.transmission = 1.;
    assert_eq!(
        gpu.set_fiber(&scene, 0, model),
        Err(FiberError::Transmission)
    );
}

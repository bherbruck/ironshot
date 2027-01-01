use super::*;
use crate::{DirectionalLight, Instance, Material, Mesh, Projection};
use glam::Mat4;
use rayon::ThreadPoolBuilder;

fn plane(scale: f32, z: f32) -> Instance {
    let points = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(x, y)| Vec3::new(x * scale, y * scale, z));
    let mesh = Mesh::new(points.to_vec(), vec![[0, 1, 2], [0, 2, 3]]).unwrap();
    Instance::new(mesh, Material::default())
}

fn camera() -> Camera {
    Camera {
        eye: Vec3::Z * 3.0,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 2.0 },
        near: 0.1,
        far: 10.0,
        ..Default::default()
    }
}

fn dark() -> Scene {
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.lights.clear();
    scene
}

#[test]
fn coverage_choices_do_not_lock_together_between_bounces() {
    let samples = (0..1024).map(|i| Sample::new(0, 93, i));
    for a in 1..5 {
        for b in a + 1..=5 {
            let both = samples
                .clone()
                .filter(|s| s.opacity(a, 0) < 0.5 && s.opacity(b, 0) < 0.5)
                .count();
            assert_eq!(both, 256, "bounces {a}, {b}");
        }
    }
}

#[test]
fn shadow_blocker_only_affects_lighting() {
    let mut scene = dark();
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(Vec3::new(1.0, 0.0, 1.0), Vec3::ONE));
    let id = scene.push(plane(1.0, 0.0));
    let mut tracer = PathTracer {
        samples: 1,
        bounces: 0,
        seed: 0,
    };
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    tracer.render(&scene, &camera(), &mut frame);
    assert!(frame.linear[0].x > 0.0);
    let z = frame.depth[0];
    scene.push(plane(0.5, 1.0).with_transform(Mat4::from_translation(Vec3::X)));
    tracer.render(&scene, &camera(), &mut frame);
    assert_eq!(frame.linear[0], Vec3::ZERO);
    assert_eq!(frame.depth[0], z);
    assert_eq!(frame.ids, [id]);
}

#[test]
fn emission_behind_camera_is_sampled_with_and_without_bounces() {
    let mut scene = dark();
    scene.push(plane(1.0, 0.0));
    let mut emitter = plane(2.0, 4.0);
    emitter.material.emission = Vec3::X;
    scene.push(emitter);
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    let mut tracer = PathTracer {
        samples: 32,
        bounces: 0,
        seed: 0,
    };
    tracer.render(&scene, &camera(), &mut frame);
    assert!(frame.linear[0].x > 0.0);
    tracer.bounces = 1;
    tracer.render(&scene, &camera(), &mut frame);
    assert!(frame.linear[0].x > 0.0);
    assert_eq!(frame.linear[0].y, 0.0);
}

#[test]
fn bvh_finds_nearest_visible_in_clip_range() {
    let mut scene = Scene::default();
    for i in 0..20 {
        scene.push(plane(1.0, -(i as f32) * 0.25));
    }
    scene.push(plane(1.0, 2.95));
    scene.instances[0].visible = false;
    let mut frame = Frame::new(1, 1).unwrap();
    PathTracer::default().render(&scene, &camera(), &mut frame);
    let pick = frame.pick(0, 0).unwrap();
    assert_eq!(pick.id, scene.instances[1].id);
    assert!((pick.depth - (3.25 - 0.1) / 9.9).abs() < 1e-5);
    PathTracer::default().render(&Scene::default(), &camera(), &mut frame);
    assert!(frame.pick(0, 0).is_none() && frame.depth[0].is_infinite());
}

#[test]
fn worker_schedule_does_not_change_pixels() {
    let mut scene = Scene::default();
    scene.push(plane(0.79, 0.0));
    let prepared = PathTracer::default().prepare(&scene);
    let render = |workers| {
        let mut frame = Frame::new(15, 11).unwrap();
        let pool = ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        pool.install(|| prepared.render(&camera(), &mut frame));
        frame
    };
    let a = render(1);
    let b = render(3);
    assert_eq!(a.rgba, b.rgba);
    assert_eq!(a.ids, b.ids);
    assert_eq!(a.depth, b.depth);
}

#[test]
fn adaptive_stops_flat_background_and_respects_budget() {
    let scene = dark();
    let tracer = PathTracer {
        samples: 32,
        ..Default::default()
    };
    let mut frame = Frame::new(6, 7).unwrap();
    let adaptive = AdaptiveSampling {
        min_samples: 5,
        ..Default::default()
    };
    assert_eq!(
        tracer.render_adaptive(&scene, &camera(), &mut frame, adaptive),
        6 * 7 * 5
    );
    let tiny = PathTracer {
        samples: 2,
        ..tracer
    };
    assert_eq!(
        tiny.render_adaptive(&scene, &camera(), &mut frame, adaptive),
        6 * 7 * 2
    );
}

#[test]
fn progressive_batches_equal_one_exposure_bit_for_bit() {
    let mut scene = Scene::default();
    scene.push(plane(0.67, 0.0));
    let tracer = PathTracer {
        samples: 13,
        ..Default::default()
    };
    let prepared = tracer.prepare(&scene);
    let mut whole = Frame::new(11, 8).unwrap();
    whole.enable_linear();
    let mut split = whole.clone();
    let mut view = prepared.progressive(&camera(), &split);
    assert_eq!(view.advance(&mut split, 1), 1);
    assert_eq!(view.advance(&mut split, 5), 6);
    assert_eq!(view.advance(&mut split, u32::MAX), 13);
    prepared.render(&camera(), &mut whole);
    assert_eq!(whole.linear, split.linear);
    assert_eq!(whole.rgba, split.rgba);
    assert_eq!(whole.faces, split.faces);
    assert_eq!(whole.ids, split.ids);
}

fn sample_center(scene: &Scene, samples: u32, bounces: u32) -> Vec3 {
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    let mut cam = camera();
    cam.projection = Projection::Orthographic { height: 0.001 };
    PathTracer {
        samples,
        bounces,
        seed: 42,
    }
    .render(scene, &cam, &mut frame);
    frame.linear[0]
}

#[test]
fn glass_attenuates_by_distance_and_not_interface_count() {
    let mut scene = dark();
    scene.lighting.ambient = Vec3::ONE;
    let glass = Material {
        base_ior: 1.0,
        roughness: 0.0,
        transmission: 1.0,
        absorption: Vec3::new(0.0, 1.0, 2.0),
        ..Default::default()
    };
    let slab = crate::geometry::cuboid(Vec3::new(4.0, 4.0, 1.25)).unwrap();
    scene.push(Instance::new(slab, glass));
    let result = sample_center(&scene, 1, 2);
    assert!(
        result.abs_diff_eq(glass.transmittance(1.25), 1e-5),
        "{result:?}"
    );
}

#[test]
fn uniform_environment_mis_preserves_white_furnace() {
    use crate::shading::Hdri;
    let mut scene = dark();
    let mut target = plane(2.0, 0.0);
    target.material = Material {
        albedo: Vec3::ONE,
        base_ior: 1.0,
        ..Default::default()
    };
    scene.push(target);
    scene.lighting.hdri = Some(Hdri::new(4, 2, vec![Vec3::ONE; 8]).unwrap().into());
    let radiance = sample_center(&scene, 1024, 1);
    assert!(radiance.abs_diff_eq(Vec3::ONE, 0.025), "{radiance:?}");
}

#[test]
fn area_light_mis_agrees_with_direct_integration_and_respects_visibility() {
    use crate::shading::AreaLight;
    let mut scene = dark();
    scene.push(plane(1.0, 0.0));
    // This panel subtends a large enough angle for reflections to find
    // it often. Omitting the MIS weights would count its energy twice.
    scene.lighting.areas.push(AreaLight::new(
        Vec3::Z * 4.0,
        Vec3::X * 5.0,
        -Vec3::Y * 5.0,
        Vec3::ONE,
    ));
    let direct = sample_center(&scene, 1024, 0);
    let combined = sample_center(&scene, 1024, 1);
    assert!(
        direct.x > 0.05 && direct.abs_diff_eq(combined, 0.008),
        "{direct:?} {combined:?}"
    );
    scene.push(plane(6.0, 3.5));
    assert_eq!(sample_center(&scene, 16, 0), Vec3::ZERO);
}

#[test]
fn disk_spread_conserves_power_in_both_light_sampling_strategies() {
    use crate::shading::AreaLight;
    let mut scene = dark();
    let mut receiver = plane(2., 0.);
    receiver.material = Material {
        albedo: Vec3::ONE,
        base_ior: 1.,
        ..Default::default()
    };
    scene.push(receiver);
    // A circular card one radius above a diffuse point covers a projected
    // solid angle of pi/2. Limiting its half-spread to 45 degrees puts the
    // entire normalized emission profile inside that same disk.
    let disk = AreaLight::ellipse(Vec3::Z * 4., Vec3::X * 8., -Vec3::Y * 8., Vec3::ONE);
    scene.lighting.areas.push(disk);
    let broad = sample_center(&scene, 1024, 1);
    assert!(broad.abs_diff_eq(Vec3::splat(0.5), 0.025), "{broad:?}");
    scene.lighting.areas[0] = disk.with_spread(std::f32::consts::FRAC_PI_2);
    let explicit = sample_center(&scene, 1024, 0);
    let combined = sample_center(&scene, 1024, 1);
    assert!(explicit.abs_diff_eq(Vec3::ONE, 0.025), "{explicit:?}");
    assert!(combined.abs_diff_eq(Vec3::ONE, 0.035), "{combined:?}");
}

#[test]
fn brushed_vndf_sampling_follows_grain() {
    let mut ratio = 0.0;
    let mat = Material {
        anisotropy: 0.95,
        tangent: Vec3::X,
        roughness: 0.25,
        ..Material::steel()
    };
    for i in 0..256 {
        if let Some((dir, weight, pdf)) =
            sampling::scatter(&mat, Vec3::Z, Vec3::Z, Sample::new(0, 12, i), 8)
        {
            assert!(weight.is_finite() && pdf > 0.0);
            ratio += dir.x.abs() - dir.y.abs();
        }
    }
    assert!(ratio > 10.0, "{ratio}");
}

#[test]
fn cloudy_solid_ballistic_and_scattered_light_balance() {
    let mut scene = dark();
    scene.lighting.ambient = Vec3::ONE;
    let resin = Material {
        base_ior: 1.0,
        roughness: 0.0,
        transmission: 1.0,
        scattering: 0.7,
        phase_g: 0.45,
        ..Default::default()
    };
    let block = crate::geometry::cuboid(Vec3::ONE).unwrap();
    scene.push(Instance::new(block, resin));
    // With two events only rays passing through both faces unscattered
    // can escape. More events restore energy in this unabsorbing medium.
    let direct = sample_center(&scene, 1024, 2);
    assert!((direct.x - (-0.7_f32).exp()).abs() < 0.01, "{direct:?}");
    let scattered = sample_center(&scene, 1024, 16);
    assert!((scattered.x - 1.0).abs() < 0.04, "{scattered:?}");
}

#[test]
fn nested_solids_replace_enclosing_medium_until_exit() {
    let mut scene = dark();
    scene.lighting.ambient = Vec3::ONE;
    let glass = Material {
        base_ior: 1.0,
        roughness: 0.0,
        transmission: 1.0,
        absorption: Vec3::X,
        ..Default::default()
    };
    scene.push(Instance::new(
        crate::geometry::cuboid(Vec3::splat(2.0)).unwrap(),
        glass,
    ));
    scene.push(Instance::new(
        crate::geometry::cuboid(Vec3::ONE).unwrap(),
        Material {
            absorption: Vec3::Y,
            ..glass
        },
    ));
    // Each material occupies one unit in Z. Russian roulette makes
    // the estimate noisy, but it must retain equal red and green energy.
    let result = sample_center(&scene, 1024, 4);
    let expected = Vec3::new((-1.0_f32).exp(), (-1.0_f32).exp(), 1.0);
    assert!(result.abs_diff_eq(expected, 0.02), "{result:?}");
}

#[test]
fn camera_inside_transmissive_shell_integrates_initial_segment() {
    let mut scene = dark();
    scene.lighting.ambient = Vec3::ONE;
    let glass = Material {
        base_ior: 1.0,
        roughness: 0.0,
        transmission: 1.0,
        absorption: Vec3::Y,
        ..Default::default()
    };
    scene.push(Instance::new(
        crate::geometry::cuboid(Vec3::splat(8.0)).unwrap(),
        glass,
    ));
    let result = sample_center(&scene, 1, 1);
    assert!(
        result.abs_diff_eq(glass.transmittance(7.0), 1e-6),
        "{result:?}"
    );
}

// Independent midpoint quadrature for a square parallel to the receiver.
// The camera is on the +Z axis, the receiver normal is +Z and the emitter
// is behind the eye at z=4. No PDF or MIS code enters this reference.
fn square_reference(material: &Material, half: f32, radiance: Vec3) -> Vec3 {
    let n = 128;
    let step = 2.0 * half / n as f32;
    let mut integral = glam::DVec3::ZERO;
    let offset = |i| (i as f32 + 0.5) * step - half;
    for y in 0..n {
        for x in 0..n {
            let p = Vec3::new(offset(x), offset(y), 4.0);
            let l = p.normalize();
            let brdf = material.brdf(Vec3::Z, Vec3::Z, l);
            integral +=
                (brdf * radiance * (l.z * l.z * step * step / p.length_squared())).as_dvec3();
        }
    }
    integral.as_vec3()
}

fn lit_square(half: f32, radiance: Vec3) -> Scene {
    let mut scene = dark();
    scene.push(plane(1.0, 0.0));
    let mut lamp = plane(half, 4.0);
    lamp.material.emission = radiance;
    scene.push(lamp);
    scene
}

#[test]
fn tiny_mesh_light_converges_when_bsdf_paths_miss() {
    let scene = lit_square(0.01, Vec3::splat(100_000.0));
    let expected = square_reference(&scene.instances[0].material, 0.01, Vec3::splat(100_000.0));
    let actual = sample_center(&scene, 8, 1);
    assert!(
        (actual.x / expected.x - 1.0).abs() < 0.001,
        "{actual:?} vs {expected:?}"
    );

    // Same paths without next-event estimation rarely find a light
    // subtending just 0.000025 steradians.
    let mut bsdf = PathTracer {
        samples: 8,
        bounces: 1,
        seed: 42,
    }
    .prepare(&scene);
    bsdf.emitters = Emitters::default();
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    let mut cam = camera();
    cam.projection = Projection::Orthographic { height: 0.001 };
    bsdf.render(&cam, &mut frame);
    assert_eq!(frame.linear[0], Vec3::ZERO);
}

#[test]
fn mesh_mis_and_direct_agree_with_independent_area_integral() {
    let radiance = Vec3::new(0.5, 1.0, 3.0);
    let mut scene = lit_square(3.0, radiance);
    let expected = square_reference(&scene.instances[0].material, 3.0, radiance);
    for bounces in [0, 1] {
        let actual = sample_center(&scene, 1024, bounces);
        assert!(
            (actual / expected - Vec3::ONE).abs().max_element() < 0.03,
            "{actual:?} vs {expected:?} at {bounces} bounces"
        );
    }
    scene.push(plane(3.0, 3.5));
    assert_eq!(sample_center(&scene, 64, 1), Vec3::ZERO);
}

#[test]
fn hidden_mesh_light_illuminates_receiver_only_via_a_second_surface() {
    let mut scene = dark();
    scene.push(plane(0.5, 0.0));
    // The lamp is behind the receiver. Only the ceiling above the eye
    // can reflect its light onto the front of the receiver.
    scene.push(plane(5.0, 4.0));
    let mut lamp = plane(0.005, -1.0).with_transform(Mat4::from_translation(2.0 * Vec3::X));
    lamp.material.emission = Vec3::Y * 1_000_000.0;
    scene.push(lamp);
    assert_eq!(sample_center(&scene, 64, 0), Vec3::ZERO);
    let indirect = sample_center(&scene, 512, 1);
    assert_eq!(indirect.x + indirect.z, 0.0);
    assert!(indirect.y > 0.02, "{indirect:?}");
    scene.instances[1].visible = false;
    assert_eq!(sample_center(&scene, 64, 2), Vec3::ZERO);
}

#[test]
fn volume_scattering_samples_embedded_mesh_light_with_beer_attenuation() {
    let mut scene = dark();
    let glass = Material {
        base_ior: 1.0,
        scattering: 1.0,
        phase_g: 0.4,
        absorption: Vec3::new(0.0, 0.5, 2.0),
        ..Material::glass()
    };
    scene.push(Instance::new(
        crate::geometry::cuboid(Vec3::splat(8.0)).unwrap(),
        glass,
    ));
    // A tiny backlight of unit area times radiance is half a unit
    // behind the eye. Both the camera and light are inside the volume.
    let mut lamp = plane(0.005, 3.5);
    lamp.material.emission = Vec3::splat(10_000.0);
    scene.push(lamp);
    // Integrate the single-scattering term down the seven-unit viewing
    // segment, approximating the small panel by its point limit.
    let mut reference = Vec3::ZERO;
    let dt = 7.0 / 4096.0;
    let phase =
        (1.0 - glass.phase_g) / (4.0 * std::f32::consts::PI * (1.0 + glass.phase_g).powi(2));
    for i in 0..4096 {
        let t = (i as f32 + 0.5) * dt;
        let d = t + 0.5;
        let visibility = (-(glass.absorption + Vec3::ONE) * (t + d)).exp();
        reference += visibility * (phase * dt / (d * d));
    }
    let actual = sample_center(&scene, 1024, 0);
    assert!(
        (actual / reference - Vec3::ONE).abs().max_element() < 0.01,
        "{actual:?} vs {reference:?}"
    );
    scene.push(plane(1.0, 3.25));
    assert_eq!(sample_center(&scene, 128, 0), Vec3::ZERO);
}

#[test]
fn primary_mesh_emission_is_not_mis_weighted() {
    let mut scene = dark();
    let mut light = plane(3.0, 0.0);
    light.material.emission = Vec3::new(0.25, 3.0, 8.0);
    scene.push(light);
    assert_eq!(
        sample_center(&scene, 4, 2),
        scene.instances[0].material.emission
    );
}

pub(super) fn textured_emitter() -> Scene {
    use crate::texture::{Filter, Texture, TextureMap, TextureSet};
    let mut scene = lit_square(1.0, Vec3::splat(10.0));
    let panel = &mut scene.instances[1];
    let mesh = Mesh::new(
        panel.mesh.positions().to_vec(),
        panel.mesh.indices().to_vec(),
    )
    .unwrap()
    .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y])
    .unwrap();
    panel.mesh = mesh.into();
    let mut texels = vec![0; 8 * 4];
    texels[0..4].copy_from_slice(&[255, 0, 0, 255]);
    let mut map = TextureMap::new(Texture::from_rgba8(8, 1, texels).unwrap());
    map.filter = Filter::Nearest;
    panel.textures = Some(
        TextureSet {
            emission: Some(map),
            ..Default::default()
        }
        .into(),
    );
    scene
}

#[test]
fn textured_mesh_sampling_targets_bright_texels_and_matches_hit_pdf() {
    let mut scene = textured_emitter();
    scene.instances[1].transform = Mat4::from_scale(Vec3::new(-1.25, 0.7, 1.0));
    let prepared = PathTracer::default().prepare(&scene);
    let mut useful = 0;
    for i in 0..512 {
        let sample = Sample::new(1, 3, i);
        let origin = Vec3::Z * 0.01;
        let Some(light) =
            prepared
                .emitters
                .sample(&scene, origin, sample.draw(15), sample.pair(16))
        else {
            continue;
        };
        useful += 1;
        let ray = Ray::new(origin, light.direction);
        let hit = prepared
            .bvh
            .intersect(&ray, 0.0, f32::INFINITY, false)
            .unwrap();
        assert_eq!((hit.instance, hit.face), light.key);
        let pdf = prepared.emitters.pdf(&hit, light.direction);
        assert!((pdf / light.pdf - 1.0).abs() < 0.001);
        let actual = scene.instances[hit.instance]
            .surface(hit.face, hit.weights, hit.normal)
            .0;
        assert_eq!(light.radiance, actual.emission);
    }
    // Only one eighth of this mirrored, nonuniformly scaled panel is lit.
    assert!(useful > 450, "{useful} useful samples");
}

#[test]
fn narrow_emissive_stripe_matches_area_integral() {
    let scene = textured_emitter();
    let mut expected = 0.0;
    // Integrate the stripe [-1,-0.75] × [-1,1] at z=4.
    let mat = &scene.instances[0].material;
    for x in 0..32 {
        for y in 0..256 {
            let p = Vec3::new(
                (x as f32 + 0.5) / 128.0 - 1.0,
                (y as f32 + 0.5) / 128.0 - 1.0,
                4.0,
            );
            let l = p.normalize();
            expected += 10.0 * mat.brdf(Vec3::Z, Vec3::Z, l).x * l.z * l.z
                / (128.0 * 128.0 * p.length_squared());
        }
    }
    let pixel = sample_center(&scene, 1024, 1);
    assert_eq!(pixel.y + pixel.z, 0.0);
    assert!(
        (pixel.x / expected - 1.0).abs() < 0.04,
        "{pixel:?} vs {expected:?}"
    );
}

#[test]
fn delta_transmission_reaches_mesh_with_full_weight() {
    let mut scene = dark();
    let clear = Material {
        base_ior: 1.0,
        transmission: 1.0,
        roughness: 0.0,
        ..Default::default()
    };
    scene.push(Instance::new(
        crate::geometry::cuboid(Vec3::ONE).unwrap(),
        clear,
    ));
    let mut lamp = plane(0.1, -2.0);
    lamp.material.emission = Vec3::new(0.25, 1.0, 10.0);
    scene.push(lamp);
    assert_eq!(
        sample_center(&scene, 8, 2),
        scene.instances[1].material.emission
    );
}

#[test]
fn cached_scene_light_distribution_tracks_area_power_and_visibility() {
    let mut scene = lit_square(1.0, Vec3::ONE);
    let mut second = scene.instances[1].clone();
    second.material.emission = Vec3::splat(1.5);
    second.transform = Mat4::from_scale(Vec3::new(2.0, 1.0, 1.0));
    scene.push(second);
    let mut bvh = Bvh::default();
    let tracer = PathTracer::default();
    let count = |prepared: &PreparedScene<'_>| {
        (0..256)
            .filter(|&i| {
                prepared
                    .emitters
                    .sample(
                        prepared.scene,
                        Vec3::ZERO,
                        (i as f32 + 0.5) / 256.0,
                        Vec2::splat(0.3),
                    )
                    .unwrap()
                    .key
                    .0
                    == 1
            })
            .count()
    };
    // The second emitter initially has three times the first one's power.
    assert_eq!(count(&tracer.prepare_cached(&scene, &mut bvh)), 64);
    scene.instances[2].material.emission = Vec3::splat(0.5);
    assert_eq!(count(&tracer.prepare_cached(&scene, &mut bvh)), 128);
    scene.instances[2].visible = false;
    assert_eq!(count(&tracer.prepare_cached(&scene, &mut bvh)), 256);
}

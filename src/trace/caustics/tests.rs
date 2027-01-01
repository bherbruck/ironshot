use super::*;
use crate::{
    Camera, DirectionalLight, Frame, Instance, PathTracer, Scene, geometry, shading::AreaLight,
};
use glam::Mat4;
use rayon::ThreadPoolBuilder;

fn studio(sphere: bool, ior: f32, scale: f32) -> Scene {
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.lights = vec![DirectionalLight::new(Vec3::Z, Vec3::ONE)];
    let receiver = Material {
        albedo: Vec3::ONE,
        roughness: 1.0,
        base_ior: 1.0,
        ..Default::default()
    };
    let floor = geometry::cuboid(Vec3::new(12., 12., 0.1) * scale).unwrap();
    scene.push(
        Instance::new(floor, receiver)
            .with_transform(Mat4::from_translation(-Vec3::Z * 0.05 * scale)),
    );
    let lens = if sphere {
        geometry::sphere(scale, 32, 16).unwrap()
    } else {
        geometry::cuboid(Vec3::new(2., 2., 0.5) * scale).unwrap()
    };
    let glass = Material {
        roughness: 0.0,
        base_ior: ior,
        ..Material::glass()
    };
    scene.push(
        Instance::new(lens, glass).with_transform(Mat4::from_translation(Vec3::Z * 1.5 * scale)),
    );
    scene
}

fn prepare(scene: &Scene, photons: u32, radius: f32) -> PreparedScene<'_> {
    PathTracer {
        samples: 1,
        bounces: 0,
        seed: 13,
    }
    .prepare(scene)
    .with_caustics(Caustics {
        photons,
        radius,
        ..Default::default()
    })
}

fn center(scene: &PreparedScene<'_>, scale: f32) -> Vec3 {
    let camera = Camera {
        eye: Vec3::new(4.0, 0.0, 0.8) * scale,
        target: Vec3::ZERO,
        near: 0.01 * scale,
        far: 10.0 * scale,
        ..Default::default()
    };
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    scene.render(&camera, &mut frame);
    assert_eq!(frame.pick(0, 0).unwrap().id, scene.scene.instances[0].id);
    frame.linear().unwrap()[0]
}

#[cfg(feature = "gpu")]
mod packed_launches {
    use super::*;
    use crate::shading::PunctualLight;

    fn xyz([x, y, z, _]: [u32; 4]) -> Vec3 {
        Vec3::from_array([x, y, z].map(f32::from_bits))
    }

    #[test]
    fn cpu_samples_match_across_blocks_without_a_receiver() {
        let mut scene = studio(false, 1., 1.);
        let options = Caustics {
            photons: 1043,
            ..Default::default()
        };
        let tracer = PathTracer {
            seed: 13,
            ..Default::default()
        };
        let cpu_radius = prepare(&scene, options.photons, 0.)
            .caustic_radius()
            .unwrap();
        // With no receiver every CPU path fails, but the glass still has
        // the same projected area. Its GPU object ordinal changes to zero.
        scene.instances[0].visible = false;
        let (radius, rays) = tracer.caustic_launches(&scene, options).unwrap();
        assert_eq!(radius, cpu_radius);
        assert_eq!(rays.len(), options.photons as usize);
        assert_ne!(rays[0], rays[1024]);
        let emitters = Emitters::new(&scene);
        let sources = Sources::new(&scene, &emitters);
        for (i, [origin, direction, energy]) in rays.into_iter().enumerate() {
            let sample = Sample::new(i / 1024, tracer.seed ^ 0x62e2_49c1, (i % 1024) as u32);
            let cpu = sources.emit(sample, options.photons).unwrap();
            assert_eq!(xyz(origin), cpu.ray.origin);
            assert_eq!(xyz(direction), cpu.ray.direction);
            assert_eq!(xyz(energy), cpu.flux);
            assert_eq!([origin[3], direction[3], energy[3]], [0, u32::MAX, 5]);
        }
    }

    #[test]
    fn capture_ordinals_and_punctual_indices_precede_attenuation() {
        let mut scene = studio(false, 1., 1.);
        for sign in [-1., 1.] {
            scene.lighting.punctual.push(PunctualLight::point(
                Vec3::new(sign, 0., 4.),
                Vec3::new(1., 2., 4.),
            ));
        }
        scene.lighting.areas.push(AreaLight::new(
            4. * Vec3::Z,
            Vec3::X,
            -Vec3::Y,
            Vec3::splat(4.),
        ));
        // Hide the floor and append an emitter with a non-ordinal ID.
        scene.instances[0].visible = false;
        let panel = geometry::cuboid(Vec3::new(1., 1., 0.1)).unwrap();
        scene.push(
            Instance::new(
                panel,
                Material {
                    emission: Vec3::ONE,
                    ..Default::default()
                },
            )
            .with_transform(Mat4::from_translation(4. * Vec3::Z)),
        );
        let (radius, rays) = PathTracer::default()
            .caustic_launches(
                &scene,
                Caustics {
                    photons: 512,
                    radius: 0.15,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(radius, 0.15);
        let mut seen = [false; 5];
        for [origin, direction, energy] in rays {
            assert_eq!(origin[3], 0);
            let slot = match energy[3] {
                5 => 0, // sun
                6 | 8 => {
                    let i = (energy[3] / 2 - 2) as usize;
                    assert_eq!(direction[3] as usize, i);
                    assert_eq!(xyz(origin), scene.lighting.punctual[i - 1].position);
                    assert!(xyz(energy).x > 0.);
                    assert_eq!(xyz(energy), Vec3::splat(xyz(energy).x));
                    i
                }
                10 => 3, // card
                14 => 4, // mesh at visible object 1 after four lights
                tag => panic!("unexpected source tag {tag}"),
            };
            if !matches!(slot, 1 | 2) {
                assert_eq!(direction[3], u32::MAX);
            }
            seen[slot] = true;
        }
        assert!(seen.into_iter().all(|value| value));
    }

    #[test]
    fn rejected_emission_preserves_launch_slots() {
        let mut scene = studio(false, 1., 1.);
        scene.lighting.lights.clear();
        let options = Caustics {
            photons: 128,
            ..Default::default()
        };
        let tracer = PathTracer::default();
        assert!(tracer.caustic_launches(&scene, options).is_none());
        // Inside the target sphere the proposal covers both hemispheres.
        // A one-sided card rejects every direction behind the source.
        scene
            .lighting
            .areas
            .push(AreaLight::new(1.5 * Vec3::Z, Vec3::X, Vec3::Y, Vec3::ONE));
        let (_, rays) = tracer.caustic_launches(&scene, options).unwrap();
        assert_eq!(rays.len(), options.photons as usize);
        let emitters = Emitters::new(&scene);
        let sources = Sources::new(&scene, &emitters);
        let mut misses = 0;
        for (index, [_, direction, energy]) in rays.into_iter().enumerate() {
            assert_eq!(direction[3], u32::MAX);
            if sources
                .launch(tracer.seed, options.photons, index as u32)
                .is_none()
            {
                assert_eq!(xyz(energy), Vec3::ZERO);
                misses += 1;
            } else {
                assert_eq!(energy[3], 4);
                assert!(xyz(direction).z > 0.);
            }
        }
        assert!((1..options.photons).contains(&misses));
    }
}

#[test]
fn clouds_above_mesh_bounds_filter_parallel_photons_before_refraction() {
    use crate::trace::{VolumeGrid, VolumeMedium};
    let scene = studio(false, 1., 1.);
    let cloud = VolumeGrid::from_fn(
        Vec3::new(-2., -2., 20.),
        Vec3::new(2., 2., 21.),
        [1; 3],
        VolumeMedium {
            absorption: Vec3::X * std::f32::consts::LN_2,
            scattering: std::f32::consts::LN_2,
            ..Default::default()
        },
        |_| 1.,
    )
    .unwrap();
    let shot = prepare(&scene, 256, 0.2).with_volume(cloud);
    let flux: Vec3 = shot.caustics.unwrap().points.iter().map(|p| p.flux).sum();
    assert!(flux.abs_diff_eq(Vec3::new(1., 2., 2.), 1e-4), "{flux:?}");
}

#[test]
fn lens_focus_is_refraction_and_not_shadow_brightening() {
    let flat = studio(true, 1.0, 1.0);
    let lens = studio(true, 1.5, 1.0);
    assert_eq!(center(&prepare(&lens, 0, 0.), 1.), Vec3::ZERO);
    let uniform = center(&prepare(&flat, 4096, 0.18), 1.).x;
    let focused = center(&prepare(&lens, 4096, 0.18), 1.).x;
    assert!(uniform > 0.15 && uniform < 0.55, "{uniform}");
    assert!(
        focused > 5.0 * uniform,
        "focused {focused} vs clear {uniform}"
    );
}

#[test]
fn slab_conserves_incident_flux_across_budgets_and_shared_sources() {
    let mut scene = studio(false, 1., 1.);
    scene.instances[1].material.absorption = Vec3::X * (2.0 * std::f32::consts::LN_2);
    // Projected area is four, path length inside the slab is 0.5.
    for count in [256, 2048] {
        let map = prepare(&scene, count, 0.2);
        assert_eq!(map.caustic_photons(), count as usize);
        let flux = map
            .caustics
            .unwrap()
            .points
            .iter()
            .map(|p| p.flux)
            .sum::<Vec3>();
        assert!(flux.abs_diff_eq(Vec3::new(2.0, 4.0, 4.0), 1e-4), "{flux:?}");
        scene.lighting.lights = vec![DirectionalLight::new(Vec3::Z, Vec3::splat(0.5)); 2];
    }
}

#[test]
fn dispersive_prism_bends_blue_photons_farther_than_red() {
    let mut scene = studio(false, 1.6, 1.0);
    let prism = &mut scene.instances[1];
    let angle = 30_f32.to_radians();
    let shape = geometry::cuboid(Vec3::new(1.0, 1.0, 0.8)).unwrap();
    let mut positions = shape.positions().to_vec();
    for point in &mut positions {
        if point.z < 0.0 {
            point.z += angle.tan() * point.x;
        }
    }
    prism.mesh = crate::Mesh::new(positions, shape.indices().to_vec())
        .unwrap()
        .into();
    prism.transform = Mat4::from_translation(Vec3::Z * 4.4);
    prism.material.abbe = 20.0;
    let prepared = prepare(&scene, 16_384, 0.1);
    let mut flux = Vec3::ZERO;
    let mut center = Vec3::ZERO;
    for photon in &prepared.caustics.unwrap().points {
        flux += photon.flux;
        center += photon.flux * photon.position.x;
    }
    // The entrance area is one. Two air/glass crossings lose around
    // twelve percent of the beam to Fresnel reflection.
    assert!(
        flux.min_element() > 0.78 && flux.max_element() < 0.97,
        "{flux:?}"
    );
    let x = center / flux;
    assert!(x.x > x.y + 0.02 && x.y > x.z + 0.04, "{x:?}");
}

#[test]
fn scale_and_parallel_schedule_preserve_the_kernel() {
    let probe = |workers, scale| {
        let pool = ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        let scene = studio(false, 1.0, scale);
        pool.install(|| {
            let prepared = prepare(&scene, 1024, 0.);
            (
                prepared.caustic_radius().unwrap() / scale,
                center(&prepared, scale),
            )
        })
    };
    let baseline = probe(1, 1.0);
    assert_eq!(baseline, probe(3, 1.0));
    let large = probe(2, 100.);
    assert!((baseline.0 - large.0).abs() < 1e-5);
    assert!(baseline.1.abs_diff_eq(large.1, 1e-4));
}

#[test]
fn area_source_focus_and_blockers() {
    let mut scene = studio(true, 1.5, 1.0);
    scene.lighting.lights.clear();
    scene.lighting.areas.push(AreaLight::new(
        Vec3::Z * 6.,
        Vec3::X * 0.5,
        -Vec3::Y * 0.5,
        Vec3::splat(144.),
    ));
    let lit = prepare(&scene, 4096, 0.22);
    assert!(lit.caustic_photons() > 300);
    assert!(center(&lit, 1.0).x > 0.4);
    let blocker = geometry::cuboid(Vec3::new(5., 5., 0.1)).unwrap();
    scene.push(
        Instance::new(blocker, Material::default())
            .with_transform(Mat4::from_translation(Vec3::Z * 4.)),
    );
    let dark = prepare(&scene, 512, 0.22);
    assert_eq!(dark.caustic_photons(), 0);
    assert_eq!(center(&dark, 1.), Vec3::ZERO);
}

#[test]
fn narrow_skewed_disk_launches_the_normalized_cone_through_glass() {
    let mut scene = studio(false, 1., 1.);
    scene.lighting.lights.clear();
    // The entire narrow cone fits through the index-matched slab. Aim the
    // front away from the slab to exercise back-side selection.
    let mut disk = AreaLight::ellipse(
        Vec3::Z * 4.,
        Vec3::X * 0.6,
        Vec3::new(0.25, 0.5, 0.),
        Vec3::new(1., 2., 4.),
    )
    .with_spread(0.02);
    scene.lighting.areas.push(disk);
    assert_eq!(prepare(&scene, 64, 0.2).caustic_photons(), 0);
    disk.two_sided = true;
    scene.lighting.areas[0] = disk;
    let shot = PathTracer::default().prepare(&scene);
    let sources = Sources::new(&scene, &shot.emitters);
    let mut radial = 0.;
    let mut weighted_angle = 0.;
    let mut power = 0.;
    let count = 1024;
    for i in 0..count {
        let path = sources.emit(Sample::new(0, 99, i), count).unwrap();
        let p = path.ray.origin - disk.center;
        let y = p.y / disk.v.y;
        let x = (p.x - y * disk.v.x) / disk.u.x;
        let radius2 = 4. * (x * x + y * y);
        assert!(radius2 <= 1.00001);
        radial += radius2;
        assert!(path.ray.direction.z < 0.);
        let angle = path.ray.direction.truncate().length() / (0.5 * disk.spread).sin();
        assert!(angle <= 1.00001);
        power += path.flux.x;
        weighted_angle += path.flux.x * angle * angle;
    }
    // Area-uniform origins give E[r²] = 1/2. At small angles the power
    // profile approaches 6r(1-r), with second moment 3/10.
    assert!((radial / count as f32 - 0.5).abs() < 0.01);
    assert!((weighted_angle / power - 0.3).abs() < 0.003);
    let prepared = prepare(&scene, count, 0.2);
    assert!(prepared.caustic_photons() > 1000);
    let flux = prepared
        .caustics
        .unwrap()
        .points
        .iter()
        .map(|p| p.flux)
        .sum::<Vec3>();
    let expected = disk.radiance * (PI * PI * 0.6 * 0.5 / 4.);
    assert!(
        (flux / expected).abs_diff_eq(Vec3::ONE, 0.005),
        "{flux:?} vs {expected:?}"
    );
}

#[test]
fn two_sided_photon_launch_counts_both_hemispheres_when_target_straddles_card() {
    let mut scene = studio(false, 1., 1.);
    scene.lighting.lights.clear();
    let mut disk =
        AreaLight::ellipse_from_flux(Vec3::Z * 1.5, Vec3::X, Vec3::Y, Vec3::ONE).with_spread(0.3);
    disk.two_sided = true;
    scene.lighting.areas.push(disk);
    let shot = PathTracer::default().prepare(&scene);
    let sources = Sources::new(&scene, &shot.emitters);
    let mut sides = [0.; 2];
    for i in 0..1024 {
        let path = sources.emit(Sample::new(0, 81, i), 1024).unwrap();
        sides[usize::from(path.ray.direction.z > 0.)] += path.flux.x;
    }
    for power in sides {
        assert!((power - 1.).abs() < 0.01, "{power}");
    }
}

#[test]
fn point_photon_flux_matches_solid_angle_and_respects_spot_orientation() {
    use crate::shading::{PunctualLight, Spot};
    use crate::trace::passes::LightPass;

    let mut scene = studio(false, 1.0, 1.0);
    scene.lighting.lights.clear();
    let intensity = Vec3::new(1.0, 2.0, 4.0);
    scene
        .lighting
        .punctual
        .push(PunctualLight::point(4.0 * Vec3::Z, intensity));
    // The square subtends a known solid angle at the point source.
    // Index-matched glass leaves all transmitted photons on the floor.
    let d = 4.0_f32 - 1.75;
    let omega = 4.0 * (1.0 / (d * (d * d + 2.0).sqrt())).atan();
    let prepared = prepare(&scene, 8192, 0.35);
    let flux = prepared
        .caustics
        .as_ref()
        .unwrap()
        .points
        .iter()
        .map(|p| p.flux)
        .sum::<Vec3>();
    assert!(
        (flux / (intensity * omega)).abs_diff_eq(Vec3::ONE, 0.025),
        "{flux:?}"
    );
    let camera = Camera {
        eye: Vec3::new(4., 0., 0.8),
        target: Vec3::ZERO,
        ..Default::default()
    };
    let mut frame = Frame::new(1, 1).unwrap();
    let pass = prepared
        .render_lighting(&camera, &mut frame, None)
        .unwrap()
        .pixels()[0];
    assert!(pass[LightPass::DiffuseIndirect].x > 0.0);
    assert_eq!(pass[LightPass::DiffuseDirect], Vec3::ZERO);
    assert!(pass.beauty().abs_diff_eq(frame.linear[0], 1e-6));
    scene.lighting.punctual[0].spot = Some(Spot {
        direction: Vec3::Z,
        inner: 0.1,
        outer: 0.2,
    });
    assert_eq!(prepare(&scene, 128, 0.35).caustic_photons(), 0);
}

#[test]
fn area_paths_are_not_counted_again_after_refraction() {
    check_refraction(false);
}

#[test]
fn mesh_paths_are_not_counted_again_after_refraction() {
    check_refraction(true);
}

#[test]
fn textured_mesh_photons_follow_the_emitting_stripe() {
    let mut scene = studio(true, 1.5, 1.0);
    scene.lighting.lights.clear();
    // Transform just the bright red stripe of the textured panel over
    // the lens. The remaining seven eighths contribute no photons.
    let mut panel = crate::trace::tests::textured_emitter()
        .instances
        .pop()
        .unwrap();
    panel.material.emission = Vec3::splat(512.0);
    panel.transform = Mat4::from_translation(Vec3::new(0.875, 0., 2.))
        * Mat4::from_scale(Vec3::new(1., 0.125, 1.));
    scene.push(panel);
    let prepared = prepare(&scene, 4096, 0.22);
    // Uniform area sampling would waste most of the budget on black.
    assert!(prepared.caustic_photons() > 500);
    let color = center(&prepared, 1.0);
    assert!(color.x > 0.2 && color.y + color.z == 0.0, "{color:?}");
}

/// Index-matched glass introduces no bending. Its estimate should match
/// the unobstructed panel, including when camera paths have enough bounces
/// to traverse both interfaces and reach the same source.
fn check_refraction(mesh: bool) {
    let mut scene = studio(false, 1.0, 1.0);
    scene.lighting.lights.clear();
    let panel = AreaLight::new(Vec3::Z * 4., Vec3::X * 1.5, -Vec3::Y * 1.5, Vec3::splat(8.));
    if mesh {
        let lamp = crate::Mesh::new(
            [
                glam::Vec2::ZERO,
                glam::Vec2::X,
                glam::Vec2::ONE,
                glam::Vec2::Y,
            ]
            .map(|uv| panel.point(uv))
            .to_vec(),
            vec![[0, 1, 2], [0, 2, 3]],
        )
        .unwrap();
        scene.push(Instance::new(
            lamp,
            Material {
                emission: panel.radiance,
                albedo: Vec3::ZERO,
                base_ior: 1.0,
                ..Default::default()
            },
        ));
    } else {
        scene.lighting.areas.push(panel);
    }
    let camera = Camera {
        eye: Vec3::new(4.0, 0.0, 0.8),
        target: Vec3::ZERO,
        projection: crate::Projection::Orthographic { height: 0.0001 },
        ..Default::default()
    };
    let render = |prepared: &PreparedScene<'_>| {
        let mut frame = Frame::new(1, 1).unwrap();
        frame.enable_linear();
        prepared.render(&camera, &mut frame);
        frame.linear().unwrap()[0].x
    };
    let tracer = PathTracer {
        samples: 512,
        bounces: 0,
        seed: 12,
    };
    scene.instances[1].visible = false;
    let reference = render(&tracer.prepare(&scene));
    scene.instances[1].visible = true;
    let mut prepared = tracer.prepare(&scene).with_caustics(Caustics {
        photons: 8192,
        radius: 0.4,
        ..Default::default()
    });
    let forward = render(&prepared);
    assert!(
        reference > 0.0 && (forward / reference - 1.0).abs() < 0.2,
        "{forward} vs {reference}"
    );
    prepared.settings.bounces = 3;
    let combined = render(&prepared);
    assert!(
        (combined / forward - 1.0).abs() < 0.005,
        "{combined} vs {forward}"
    );
}

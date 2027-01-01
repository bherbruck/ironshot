//! Source attribution must survive scattering and add back to the same
//! camera samples as a beauty-only render.
use ironshot::{
    AlphaMode, Camera, DirectionalLight, Frame, Instance, Material, Mesh, PathTracer, Projection,
    Scene, geometry,
    glam::{Mat4, Vec3, vec3},
    shading::{AreaLight, Hdri, PunctualLight},
    trace::{
        AdaptiveSampling, Caustics, PreparedScene,
        passes::{Error, LightGroups, LightPass, LightPasses, LightSource},
    },
};

fn dark() -> Scene {
    let mut s = Scene::default();
    s.lighting.lights.clear();
    s.lighting.background = Vec3::ZERO;
    s.lighting.ambient = Vec3::ZERO;
    s
}

fn camera() -> Camera {
    Camera {
        eye: 3.0 * Vec3::Z,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.001 },
        ..Default::default()
    }
}

fn plane(center: Vec3, radius: f32, material: Material) -> Instance {
    let vertices =
        [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| center + radius * vec3(x, y, 0.));
    Instance::new(
        Mesh::new(vertices.to_vec(), vec![[0, 1, 2], [0, 2, 3]]).unwrap(),
        material,
    )
}

fn tracer(samples: u32, bounces: u32) -> PathTracer {
    PathTracer {
        samples,
        bounces,
        seed: 129,
    }
}

fn groups(bindings: &[(&str, LightSource)]) -> LightGroups {
    let mut config = LightGroups::default();
    for &(name, source) in bindings {
        config.assign(name, source).unwrap();
    }
    config
}

fn check(frame: &Frame, layers: &LightPasses) {
    for (index, &beauty) in frame.linear().unwrap().iter().enumerate() {
        let grouped: Vec3 = layers.group_pixel(index).iter().sum();
        let tolerance = 3e-5 * beauty.max_element().max(1.0);
        assert!(
            beauty.abs_diff_eq(grouped, tolerance),
            "pixel {index}: {beauty:?} vs {grouped:?}"
        );
        assert!(beauty.abs_diff_eq(layers.pixels()[index].beauty(), tolerance));
    }
}

fn render(prepared: &PreparedScene<'_>, cam: &Camera, config: &LightGroups) -> LightPasses {
    let mut frame = Frame::new(1, 1).unwrap();
    let layers = prepared
        .render_grouped(cam, &mut frame, None, config)
        .unwrap();
    assert_eq!(layers.group_names(), config.names());
    check(&frame, &layers);
    layers
}

#[test]
fn named_lamps_add_analytically_and_unassigned_emission_is_retained() {
    let mut scene = dark();
    let mat = Material {
        emission: vec3(0.1, 0.2, 0.3),
        ..Default::default()
    };
    scene.push(plane(Vec3::ZERO, 1., mat));
    scene.lighting.lights = vec![
        DirectionalLight::new(Vec3::Z, Vec3::X),
        DirectionalLight::new(Vec3::Z, Vec3::Y),
    ];
    scene
        .lighting
        .punctual
        .push(PunctualLight::point(2. * Vec3::Z, 4. * Vec3::Z));
    let config = groups(&[
        ("Key", LightSource::Directional(0)),
        ("Fill", LightSource::Directional(1)),
        ("Key", LightSource::Punctual(0)),
    ]);
    let layers = render(&tracer(1, 0).prepare(&scene), &camera(), &config);
    assert_eq!(layers.group_names(), ["Other", "Key", "Fill"]);
    let values = layers.group_pixel(0);
    let brdf = mat.brdf(Vec3::Z, Vec3::Z, Vec3::Z);
    assert_eq!(values[0], mat.emission);
    assert!(values[1].abs_diff_eq(brdf * (Vec3::X + Vec3::Z), 2e-5));
    assert_eq!(values[2], brdf * Vec3::Y);
}

#[test]
fn mis_preserves_mesh_area_and_environment_origins_on_secondary_paths() {
    let mut scene = dark();
    scene.push(plane(Vec3::ZERO, 1., Material::default()));
    scene.push(plane(
        4. * Vec3::Z,
        1.5,
        Material {
            emission: 4. * Vec3::X,
            ..Default::default()
        },
    ));
    scene.instances[1].id = 791;
    scene.lighting.areas.push(AreaLight::new(
        2. * Vec3::Z,
        2. * Vec3::X,
        -2. * Vec3::Y,
        Vec3::Y,
    ));
    scene.lighting.hdri = Some(Hdri::new(4, 2, vec![Vec3::Z; 8]).unwrap().into());
    let config = groups(&[
        ("Emitter", LightSource::Mesh(791)),
        ("Card", LightSource::Area(0)),
        ("Sky", LightSource::Environment),
    ]);
    for bounces in [0, 1, 3] {
        let layers = render(&tracer(1024, bounces).prepare(&scene), &camera(), &config);
        let pixel = layers.group_pixel(0);
        assert_eq!(pixel[0], Vec3::ZERO);
        for (i, &rgb) in pixel[1..].iter().enumerate() {
            assert!(rgb[i] > 0.001);
            assert_eq!(rgb[(i + 1) % 3] + rgb[(i + 2) % 3], 0.);
        }
    }
}

#[test]
fn illumination_reached_only_by_diffuse_bounces_keeps_its_source() {
    let mut scene = dark();
    scene.push(plane(Vec3::ZERO, 0.1, Material::default()));
    scene.push(plane(vec3(1.2, 0., 4.), 0.9, Material::default()));
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(-Vec3::Z, Vec3::splat(8.)));
    let config = groups(&[("Bounce", LightSource::Directional(0))]);
    let layers = render(&tracer(1024, 1).prepare(&scene), &camera(), &config);
    let sample = layers.pixels()[0];
    assert_eq!(
        sample[LightPass::DiffuseDirect] + sample[LightPass::GlossyDirect],
        Vec3::ZERO
    );
    let indirect = sample[LightPass::DiffuseIndirect] + sample[LightPass::GlossyIndirect];
    assert!(indirect.min_element() > 0.);
    assert!(indirect.abs_diff_eq(layers.group_pixel(0)[1], 1e-6));
}

#[test]
fn group_tint_matches_rerendering_direct_and_bounced_sources() {
    let mut scene = dark();
    scene.lighting.ambient = Vec3::splat(0.04);
    scene.push(plane(Vec3::ZERO, 2., Material::default()));
    scene.push(plane(vec3(1.2, 0., 4.), 0.9, Material::default()));
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(0.4, 0., 1.), vec3(0.8, 0.5, 0.2)),
        DirectionalLight::new(-Vec3::Z, vec3(3., 4., 5.)),
    ];
    scene.lighting.areas.push(AreaLight::new(
        2. * Vec3::Z,
        Vec3::X,
        -Vec3::Y,
        vec3(1., 2., 3.),
    ));
    let config = groups(&[
        ("Fill", LightSource::Directional(1)),
        ("Fill", LightSource::Area(0)),
    ]);
    let tracer = tracer(256, 2);
    let cam = Camera {
        projection: Projection::Orthographic { height: 1. },
        ..camera()
    };
    let mut frame = Frame::new(5, 4).unwrap();
    let layers = tracer
        .prepare(&scene)
        .render_grouped(&cam, &mut frame, None, &config)
        .unwrap();
    let gain = vec3(1.8, 0., 0.6);
    // These lamps have radiance-independent proposals. A second render
    // with identical paths should agree, including the indirect term.
    scene.lighting.lights[1].radiance *= gain;
    scene.lighting.areas[0].radiance *= gain;
    tracer.prepare(&scene).render(&cam, &mut frame);
    for (index, &expected) in frame.linear().unwrap().iter().enumerate() {
        let pixel = layers.group_pixel(index);
        let edited = pixel[0] + gain * pixel[1];
        assert!(
            edited.abs_diff_eq(expected, 1e-5),
            "{edited:?} vs {expected:?}"
        );
    }
}

#[test]
fn both_volume_orders_use_the_embedded_point_source() {
    let mut scene = dark();
    scene.push(Instance::new(
        geometry::cuboid(Vec3::splat(8.)).unwrap(),
        Material {
            base_ior: 1.,
            scattering: 1.,
            ..Material::glass()
        },
    ));
    scene
        .lighting
        .punctual
        .push(PunctualLight::point(3.5 * Vec3::Z, Vec3::ONE));
    let config = groups(&[("Fog", LightSource::Punctual(0))]);
    let layers = render(&tracer(1024, 2).prepare(&scene), &camera(), &config);
    assert!(layers.pixels()[0][LightPass::VolumeDirect].x > 0.);
    assert!(layers.pixels()[0][LightPass::VolumeIndirect].x > 0.);
    assert_eq!(layers.group_pixel(0)[0], Vec3::ZERO);
}

#[test]
fn spectral_adaptive_and_partial_film_match_ordinary_passes_bit_for_bit() {
    let mut scene = dark();
    scene.lighting.background = Vec3::splat(0.1);
    scene.lighting.ambient = Vec3::splat(0.2);
    scene.push(Instance::new(
        geometry::sphere(0.6, 32, 16).unwrap(),
        Material {
            abbe: 25.,
            ..Material::glass()
        },
    ));
    let id = scene.push(plane(
        -Vec3::Z,
        0.8,
        Material {
            emission: vec3(0.2, 0.8, 0.4),
            opacity: 0.3,
            alpha_mode: AlphaMode::Blend,
            ..Default::default()
        },
    ));
    let config = groups(&[
        ("Panel", LightSource::Mesh(id)),
        ("World", LightSource::Environment),
        ("Backdrop", LightSource::Background),
    ]);
    let mut cam = camera();
    cam.projection = Projection::Orthographic { height: 2. };
    for transparent in [false, true] {
        let prepared = tracer(32, 6).prepare(&scene);
        let prepared = if transparent {
            prepared.with_transparent_background()
        } else {
            prepared
        };
        let mut frame = Frame::new(16, 12).unwrap();
        let mut reference = frame.clone();
        let settings = Some(AdaptiveSampling::default());
        let plain = prepared
            .render_lighting(&cam, &mut reference, settings)
            .unwrap();
        let layers = prepared
            .render_grouped(&cam, &mut frame, settings, &config)
            .unwrap();
        check(&frame, &layers);
        assert_eq!(reference.rgba(), frame.rgba());
        assert_eq!(reference.linear(), frame.linear());
        assert_eq!(plain.pixels(), layers.pixels());
        assert!(plain.group_pixel(0).is_empty());
        assert!(
            layers
                .pixels()
                .iter()
                .any(|p| p[LightPass::TransmissionIndirect].y > 0.)
        );
        let backdrop = (0..layers.pixels().len()).any(|i| layers.group_pixel(i)[3].x > 0.);
        assert_eq!(backdrop, !transparent);
    }
}

#[test]
fn caustics_retain_each_photons_original_lamp() {
    let mut scene = dark();
    scene.push(plane(Vec3::ZERO, 4., Material::default()));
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
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(Vec3::Z, Vec3::X));
    scene.lighting.areas.push(AreaLight::new(
        3. * Vec3::Z,
        Vec3::X,
        -Vec3::Y,
        10. * Vec3::Y,
    ));
    let config = groups(&[
        ("Sun", LightSource::Directional(0)),
        ("Card", LightSource::Area(0)),
    ]);
    let cam = Camera {
        eye: vec3(4., 0., 0.8),
        target: Vec3::ZERO,
        ..Default::default()
    };
    let prepared = tracer(1, 0).prepare(&scene);
    let direct = render(&prepared, &cam, &config);
    assert_eq!(direct.pixels()[0].beauty(), Vec3::ZERO);
    let map = prepared.with_caustics(Caustics {
        photons: 16384,
        radius: 0.25,
        ..Default::default()
    });
    let lit = render(&map, &cam, &config);
    let pixel = lit.group_pixel(0);
    assert_eq!(pixel[0], Vec3::ZERO);
    assert!(pixel[1].x > 0. && pixel[2].y > 0.);
    assert_eq!(pixel[1].y + pixel[2].x, 0.);
}

#[test]
fn grouped_shutter_accumulation_weights_straight_radiance_by_alpha() {
    let mut scene = dark();
    let id = scene.push(plane(
        Vec3::ZERO,
        1.,
        Material {
            alpha_mode: AlphaMode::Blend,
            ..Default::default()
        },
    ));
    let config = groups(&[("Panel", LightSource::Mesh(id))]);
    let mut combined = LightPasses::new_grouped([1, 1], &config).unwrap();
    let mut frame = Frame::new(2, 2).unwrap();
    for (opacity, emission) in [(1. / 3., Vec3::X), (2. / 3., Vec3::Y)] {
        scene.instances[0].material.opacity = opacity;
        scene.instances[0].material.emission = emission;
        let tap = tracer(1, 0)
            .prepare(&scene)
            .with_transparent_background()
            .render_grouped(&camera(), &mut frame, None, &config)
            .unwrap();
        combined.accumulate(&tap, &frame, 1.).unwrap();
    }
    let value = vec3(1. / 3., 2. / 3., 0.);
    assert!(combined.group_pixel(0)[1].abs_diff_eq(value, 1e-6));
    assert!(combined.pixels()[0].beauty().abs_diff_eq(value, 1e-6));
    let different = groups(&[("Panel", LightSource::Environment)]);
    let bad = LightPasses::new_grouped([2, 2], &different).unwrap();
    assert!(matches!(
        combined.accumulate(&bad, &frame, 1.),
        Err(Error::GroupMismatch)
    ));
}

#[test]
fn invalid_bindings_fail_before_rendering() {
    let scene = dark();
    let mut config = LightGroups::default();
    for name in ["", "Other", "bad.slot", "Key / Fill", &"x".repeat(65)] {
        assert!(matches!(
            config.assign(name, LightSource::Background),
            Err(Error::GroupName)
        ));
    }
    config.assign("Key", LightSource::Background).unwrap();
    assert!(matches!(
        config.assign("Another", LightSource::Background),
        Err(Error::DuplicateSource(_))
    ));
    assert_eq!(config.names(), ["Other", "Key"]);
    let mut frame = Frame::new(1, 1).unwrap();
    for source in [
        LightSource::Area(0),
        LightSource::Directional(0),
        LightSource::Punctual(0),
        LightSource::Mesh(0),
        LightSource::Mesh(52),
    ] {
        let missing = groups(&[("Absent", source)]);
        let result =
            tracer(1, 1)
                .prepare(&scene)
                .render_grouped(&camera(), &mut frame, None, &missing);
        assert!(matches!(result, Err(Error::MissingSource(s)) if s == source));
        assert!(frame.linear().is_none());
    }
    for i in 0..30 {
        config
            .assign(&format!("Lamp-{i}"), LightSource::Area(i))
            .unwrap();
    }
    assert!(matches!(
        config.assign("Extra", LightSource::Environment),
        Err(Error::GroupLimit)
    ));
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
mod gpu {
    use super::*;
    use ironshot::{Renderer, gpu::trace::GpuPathTracer};

    #[test]
    #[ignore = "requires a GPU"]
    fn camera_inside_cloudy_glass_records_mesh_light_as_direct_volume() {
        let mut scene = dark();
        scene.push(Instance::new(
            geometry::cuboid(vec3(4., 4., 2.)).unwrap(),
            Material {
                scattering: 0.4,
                base_ior: 1.,
                roughness: 0.,
                ..Material::glass()
            },
        ));
        let lamp = scene.push(
            plane(
                Vec3::ZERO,
                0.05,
                Material {
                    emission: Vec3::splat(100.),
                    ..Default::default()
                },
            )
            .with_transform(
                Mat4::from_translation(Vec3::X)
                    * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2),
            ),
        );
        let config = groups(&[("Lamp", LightSource::Mesh(lamp))]);
        let camera = Camera {
            eye: 0.999 * Vec3::Z,
            ..camera()
        };
        let mut gpu = GpuPathTracer::headless(128, 1).unwrap();
        let mut frame = Frame::new(24, 24).unwrap();
        let layers = gpu
            .render_lighting(&scene, &camera, &mut frame, Some(&config))
            .unwrap();
        check(&frame, &layers);
        let expected = (0..512)
            .map(|i| {
                let z = 0.999 - (i as f32 + 0.5) * 1.999 / 512.;
                let r = (1. + z * z).sqrt();
                0.4 * (-0.4 * (0.999 - z + r)).exp() / (4. * std::f32::consts::PI * r.powi(3))
            })
            .sum::<f32>()
            * 1.999
            / 512.;
        let mut measured = 0.;
        for (i, p) in layers.pixels().iter().enumerate() {
            let value = p[LightPass::VolumeDirect];
            assert!(value.abs_diff_eq(layers.group_pixel(i)[1], 1e-5));
            measured += value.x / 576.;
        }
        assert!(
            (measured / expected - 1.).abs() < 0.03,
            "measured {measured} expected {expected}"
        );
    }

    #[test]
    #[ignore = "requires a GPU"]
    fn light_groups_match_analytic_lamps_and_independent_relighting() {
        let mut gpu = GpuPathTracer::headless(8, 0).unwrap();
        let mut scene = dark();
        let mat = Material {
            emission: vec3(0.06, 0.07, 0.08),
            ..Default::default()
        };
        scene.push(plane(Vec3::ZERO, 1., mat));
        scene.lighting.lights = vec![
            DirectionalLight::new(Vec3::Z, Vec3::X),
            DirectionalLight::new(Vec3::Z, Vec3::Y),
        ];
        scene
            .lighting
            .punctual
            .push(PunctualLight::point(Vec3::Z * 2., Vec3::Z * 4.));
        let bindings = groups(&[
            ("Key", LightSource::Directional(0)),
            ("Fill", LightSource::Directional(1)),
            ("Key", LightSource::Punctual(0)),
        ]);
        let mut frame = Frame::new(19, 11).unwrap();
        let layers = gpu
            .render_lighting(&scene, &camera(), &mut frame, Some(&bindings))
            .unwrap();
        check(&frame, &layers);
        let brdf = mat.brdf(Vec3::Z, Vec3::Z, Vec3::Z);
        let p = layers.group_pixel(103);
        assert!(p[0].abs_diff_eq(mat.emission, 1e-6));
        assert!(
            p[1].abs_diff_eq(brdf * (Vec3::X + Vec3::Z), 0.0001),
            "{p:?}"
        );
        assert!(p[2].abs_diff_eq(brdf * Vec3::Y, 0.0001));
        let gain = vec3(1.5, 0.1, 0.4);
        scene.lighting.lights[0] = DirectionalLight::new(Vec3::Z, Vec3::X * gain);
        scene.lighting.punctual[0] = PunctualLight::point(Vec3::Z * 2., Vec3::Z * 4. * gain);
        let plain = gpu
            .render_lighting(&scene, &camera(), &mut frame, None)
            .unwrap();
        assert!(plain.group_names().is_empty());
        for (i, &rgb) in frame.linear().unwrap().iter().enumerate() {
            let src = layers.group_pixel(i);
            assert!(rgb.abs_diff_eq(src[0] + src[1] * gain + src[2], 1e-5));
            assert!(rgb.abs_diff_eq(plain.pixels()[i].beauty(), 1e-5));
        }
        let invalid = groups(&[("Missing", LightSource::Mesh(991))]);
        assert!(
            gpu.render_lighting(&scene, &camera(), &mut frame, Some(&invalid))
                .is_err()
        );
    }

    #[test]
    #[ignore = "requires a GPU"]
    fn spectral_transmission_mesh_and_sky_reconstruct_the_ordinary_render() {
        let mut scene = dark();
        scene.lighting.background = vec3(0.05, 0.07, 0.12);
        scene.lighting.hdri = Some(Hdri::new(4, 2, vec![Vec3::Z; 8]).unwrap().into());
        scene.lighting.areas.push(AreaLight::new(
            vec3(0.8, 0.9, 2.),
            Vec3::X,
            -Vec3::Y,
            Vec3::Y * 4.,
        ));
        let glass = Material {
            abbe: 30.,
            scattering: 0.2,
            ..Material::glass()
        };
        scene.push(Instance::new(
            geometry::sphere(0.52, 32, 16).unwrap(),
            glass,
        ));
        let mut lamp = plane(
            -Vec3::Z,
            0.78,
            Material {
                emission: Vec3::X * 2.,
                ..Default::default()
            },
        );
        lamp.visible = false;
        scene.push(lamp.clone());
        lamp.visible = true;
        scene.push(lamp);
        scene.instances[2].id = 0x12345678;
        let config = groups(&[
            ("Emitter", LightSource::Mesh(0x12345678)),
            ("Card", LightSource::Area(0)),
            ("Sky", LightSource::Environment),
            ("Backdrop", LightSource::Background),
            ("Hidden", LightSource::Mesh(2)),
        ]);
        let mut camera = camera();
        camera.projection = Projection::Orthographic { height: 2. };
        let mut frame = Frame::new(36, 27).unwrap();
        for hardware in [false, true] {
            let mut gpu = if hardware {
                GpuPathTracer::headless_with_ray_query(24, 6).unwrap()
            } else {
                GpuPathTracer::headless(24, 6).unwrap()
            };
            if hardware && !gpu.uses_ray_query() {
                continue;
            }
            let layers = gpu
                .render_lighting(&scene, &camera, &mut frame, Some(&config))
                .unwrap();
            check(&frame, &layers);
            assert!(
                layers
                    .pixels()
                    .iter()
                    .any(|p| p[LightPass::TransmissionIndirect].x > 0.2)
            );
            assert!(
                layers
                    .pixels()
                    .iter()
                    .any(|p| p[LightPass::Emission].x > 0.2)
            );
            assert!(
                layers
                    .pixels()
                    .iter()
                    .any(|p| p[LightPass::GlossyDirect].y > 0.001)
            );
            let mut totals = [Vec3::ZERO; 6];
            for i in 0..layers.pixels().len() {
                let colors = layers.group_pixel(i);
                for (dst, value) in totals.iter_mut().zip(colors) {
                    *dst += value;
                }
                assert_eq!(colors[0], Vec3::ZERO);
                assert_eq!(colors[5], Vec3::ZERO);
                for (c, &value) in colors[1..4].iter().enumerate() {
                    assert_eq!(value[(c + 1) % 3] + value[(c + 2) % 3], 0.);
                }
            }
            assert!(
                totals[1..5].iter().all(|s| s.max_element() > 0.),
                "{totals:?}"
            );
            let mut ordinary = Frame::new(36, 27).unwrap();
            ordinary.enable_linear();
            gpu.render_frame(&scene, &camera, &mut ordinary).unwrap();
            assert_eq!(ordinary.ids(), frame.ids());
            let mae = ordinary
                .linear()
                .unwrap()
                .iter()
                .zip(frame.linear().unwrap())
                .map(|(a, b)| (*a - *b).abs().element_sum())
                .sum::<f32>()
                / (36. * 27. * 3.);
            assert!(mae < 0.001, "ordinary vs lighting MAE {mae}");
        }
    }

    #[test]
    #[ignore = "requires a GPU"]
    fn all_group_slots_survive_multiple_bands_and_sample_chunks() {
        let mut scene = dark();
        let mut config = LightGroups::default();
        for i in 1..=31 {
            let mut part = plane(
                Vec3::ZERO,
                0.25,
                Material {
                    emission: Vec3::Y,
                    ..Default::default()
                },
            );
            part.visible = i == 31;
            let id = scene.push(part);
            config
                .assign(&format!("M{i}"), LightSource::Mesh(id))
                .unwrap();
        }
        let mut gpu = GpuPathTracer::headless(1, 0).unwrap();
        let mut cam = camera();
        cam.projection = Projection::Orthographic { height: 1. };
        // 401 × 251 × 43 records at 16 bytes exceeds the 64 MiB staging band.
        let mut frame = Frame::new(401, 251).unwrap();
        let layers = gpu
            .render_lighting(&scene, &cam, &mut frame, Some(&config))
            .unwrap();
        check(&frame, &layers);
        assert_eq!(layers.group_pixel(125 * 401 + 200)[31], Vec3::Y);
        assert_eq!(layers.group_pixel(251 * 401 - 1)[31], Vec3::ZERO);
        gpu.transparent = true;
        gpu.samples = 259;
        scene.instances[30].material.alpha_mode = AlphaMode::Blend;
        scene.instances[30].material.opacity = 0.5;
        let mut frame = Frame::new(27, 13).unwrap();
        let layers = gpu
            .render_lighting(&scene, &cam, &mut frame, Some(&config))
            .unwrap();
        check(&frame, &layers);
        let center = 6 * 27 + 13;
        assert!((80..=180).contains(&frame.rgba()[4 * center + 3]));
        assert_eq!(layers.group_pixel(center)[31], Vec3::Y);
        assert_eq!(layers.group_pixel(0)[31], Vec3::ZERO);
        assert_eq!(gpu.accumulated_samples(), 259);
    }
}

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

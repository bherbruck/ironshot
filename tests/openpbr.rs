use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, Mesh, PathTracer, Projection, Scene,
    glam::{Vec3, vec3},
    shading::AreaLight,
    trace::{
        OpenPbr, OpenPbrBsdf, OpenPbrError, ThinFilm,
        passes::{LightGroups, LightPass, LightSource},
    },
};
use std::f32::consts::{PI, TAU};

fn view(mu: f32) -> Vec3 {
    vec3((1. - mu * mu).sqrt(), 0., mu)
}

fn layered() -> (Material, OpenPbr) {
    let m = Material {
        albedo: vec3(0.72, 0.21, 0.15),
        metallic: 0.31,
        roughness: 0.61,
        anisotropy: 0.44,
        clearcoat: 0.68,
        coat_roughness: 0.49,
        coat_ior: 1.42,
        ..Default::default()
    };
    let p = OpenPbr {
        base_diffuse_roughness: 0.65,
        specular_color: vec3(0.4, 0.8, 0.98),
        coat_color: vec3(1., 0.87, 0.79),
        coat_anisotropy: -0.63,
        thin_film: ThinFilm {
            ior: 1.95,
            thickness_nm: 390.,
            variation_nm: 5.,
            weight: 0.89,
        },
        fuzz_weight: 0.66,
        fuzz_color: vec3(0.23, 0.77, 0.97),
        fuzz_roughness: 0.78,
        ..Default::default()
    };
    (m, p)
}

#[test]
fn film_matches_dielectric_limits_and_quarter_wave_suppression() {
    let bare = ThinFilm::default();
    let film = ThinFilm {
        weight: 1.,
        ior: 1.5_f32.sqrt(),
        ..bare
    };
    let plain = bare.reflectance(1., 1.5, 0.);
    assert!(plain.abs_diff_eq(Vec3::splat(0.04), 1e-6));
    let quarter = ThinFilm {
        thickness_nm: 550. / (4. * film.ior),
        ..film
    };
    let normal = quarter.reflectance(1., 1.5, 0.);
    assert!(
        normal.y < 0.0003 && normal.y < normal.x && normal.y < normal.z,
        "{normal:?}"
    );
    assert!(quarter.reflectance(0.2, 1.5, 0.).min_element() > 0.1);
    let blurred = ThinFilm {
        variation_nm: 500.,
        ..quarter
    }
    .reflectance(1., 1.5, 0.);
    assert!(blurred.abs_diff_eq(Vec3::splat(0.0202), 0.0005));
    for mu in [0.0, 0.2, 0.79, 1.] {
        let zero = ThinFilm {
            thickness_nm: 0.,
            ..film
        };
        assert_eq!(zero.reflectance(mu, 1.5, 0.), bare.reflectance(mu, 1.5, 0.));
    }
}

#[test]
fn disabled_specular_is_lambert_and_weight_zero_is_black() {
    let mat = Material::plastic(vec3(0.4, 0.1, 0.7));
    let p = OpenPbr {
        specular_weight: 0.,
        ..Default::default()
    };
    let kernel = p.bsdf(&mat, Vec3::Z, view(0.44)).unwrap();
    for mu in [0.1, 0.5, 0.9, 1.] {
        let r = kernel.evaluate(view(mu));
        assert_eq!(r.glossy, Vec3::ZERO);
        assert!(r.diffuse.abs_diff_eq(mat.albedo * (mu / PI), 1e-6));
        assert!((r.pdf - mu / PI).abs() < 1e-6);
    }
    let black = OpenPbr {
        base_weight: 0.,
        ..p
    }
    .bsdf(&mat, Vec3::Z, Vec3::Z)
    .unwrap();
    assert_eq!(black.evaluate(Vec3::Z).value(), Vec3::ZERO);
    assert!(black.sample(Vec3::splat(f32::NAN)).is_none());
}

#[test]
fn f82_tint_changes_the_metallic_edge_and_preserves_normal_reflection() {
    let metal = Material {
        roughness: 0.35,
        ..Material::copper()
    };
    let color = vec3(0.5, 0.71, 0.92);
    let ratio = |mu| {
        let v = view(mu);
        let highlight = |p: OpenPbr| {
            p.bsdf(&metal, Vec3::Z, v)
                .unwrap()
                .evaluate(vec3(-v.x, 0., v.z))
                .glossy
        };
        highlight(OpenPbr {
            specular_color: color,
            ..Default::default()
        }) / highlight(OpenPbr::default())
    };
    assert!(ratio(1.).abs_diff_eq(Vec3::ONE, 1e-5));
    assert!(ratio(1. / 7.).abs_diff_eq(color, 1e-5));
}

// Deterministic solid-angle quadrature. Include rejected samples as zero
// when comparing with VNDF sampling near the geometric horizon.
fn integrate(bsdf: &OpenPbrBsdf) -> (Vec3, f32) {
    let (mut reflected, mut probability) = (Vec3::ZERO, 0.);
    for i in 0..320 {
        let z = (i as f32 + 0.5) / 320.;
        let xy = (1. - z * z).sqrt();
        for j in 0..256 {
            let (s, c) = (TAU * (j as f32 + 0.5) / 256.).sin_cos();
            let r = bsdf.evaluate(vec3(c * xy, s * xy, z));
            reflected += r.value();
            probability += r.pdf;
        }
    }
    let scale = TAU / (320. * 256.);
    (reflected * scale, probability * scale)
}

fn estimate(bsdf: &OpenPbrBsdf) -> (Vec3, f32) {
    let mut total = Vec3::ZERO;
    let mut count = 0;
    let draws = 32768u32;
    for i in 0..draws {
        let u = vec3(
            (i as f32 + 0.5) / draws as f32,
            i.reverse_bits() as f32 / 4294967296.,
            (i as f64 * 0.618033988749895).fract() as f32,
        );
        if let Some(sample) = bsdf.sample(u) {
            assert!(sample.direction.is_normalized());
            let r = bsdf.evaluate(sample.direction);
            assert_eq!(sample.pdf, r.pdf);
            assert!(sample.weight.is_finite() && sample.weight.min_element() >= 0.);
            assert!((sample.weight - r.value() / r.pdf).abs().max_element() < 1e-5);
            total += sample.weight;
            count += 1;
        }
    }
    (total / draws as f32, count as f32 / draws as f32)
}

#[test]
fn all_four_lobes_match_independent_hemisphere_quadrature() {
    let (m, p) = layered();
    let kernel = p.bsdf(&m, Vec3::Z, view(0.33)).unwrap();
    let (reference, density) = integrate(&kernel);
    let (sampled, accepted) = estimate(&kernel);
    assert!(reference.min_element() > 0. && reference.max_element() < 1.);
    assert!(
        (density - accepted).abs() < 0.006,
        "{density} vs {accepted}"
    );
    assert!(
        reference.abs_diff_eq(sampled, 0.006),
        "{reference:?} vs {sampled:?}"
    );
}

#[test]
fn white_furnace_recovers_energy_across_rough_diffuse_metal_coat_and_fuzz() {
    let white = Material {
        albedo: Vec3::ONE,
        roughness: 0.68,
        ..Default::default()
    };
    let diffuse = OpenPbr {
        specular_weight: 0.,
        base_diffuse_roughness: 1.,
        ..Default::default()
    };
    let coat = Material {
        clearcoat: 1.,
        coat_roughness: 0.34,
        ..white
    };
    let outer = OpenPbr {
        fuzz_weight: 0.97,
        fuzz_roughness: 0.72,
        thin_film: ThinFilm {
            weight: 1.,
            ior: 1.77,
            thickness_nm: 378.,
            variation_nm: 0.,
        },
        ..Default::default()
    };
    for (mat, finish) in [
        (white, diffuse),
        (
            Material {
                metallic: 1.,
                anisotropy: -0.65,
                ..white
            },
            OpenPbr::default(),
        ),
        (coat, outer),
    ] {
        for mu in [0.23, 0.86] {
            let kernel = finish.bsdf(&mat, Vec3::Z, view(mu)).unwrap();
            let (value, _) = estimate(&kernel);
            assert!(
                value.abs_diff_eq(Vec3::ONE, 0.022),
                "mu={mu}, metal={}, coat={}, {value:?}",
                mat.metallic,
                mat.clearcoat
            );
        }
    }
}

fn scene(mat: Material) -> (Scene, Camera) {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::ZERO;
    let positions = vec![vec3(-5., -5., 0.), vec3(5., -5., 0.), vec3(0., 5., 0.)];
    scene.push(Instance::new(
        Mesh::new(positions, vec![[0, 1, 2]]).unwrap(),
        mat,
    ));
    let camera = Camera {
        eye: view(0.57) * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.01 },
        ..Default::default()
    };
    (scene, camera)
}

#[test]
fn delta_light_aovs_match_the_same_directional_kernel_and_rebinding_replaces() {
    let (m, p) = layered();
    let (mut s, c) = scene(m);
    let dir = vec3(-0.63, 0.28, 0.59).normalize();
    let power = vec3(2., 4., 0.93);
    s.lighting.lights.push(DirectionalLight::new(dir, power));
    let shot = PathTracer {
        samples: 1,
        bounces: 0,
        seed: 9,
    }
    .prepare(&s)
    .with_openpbr(0, OpenPbr::default())
    .unwrap()
    .with_openpbr(0, p)
    .unwrap();
    let mut frame = Frame::new(1, 1).unwrap();
    let mut groups = LightGroups::default();
    groups.assign("Key", LightSource::Directional(0)).unwrap();
    let layers = shot.render_grouped(&c, &mut frame, None, &groups).unwrap();
    let r = p
        .bsdf(&m, Vec3::Z, c.eye.normalize())
        .unwrap()
        .evaluate(dir);
    let pixel = layers.pixels()[0];
    assert!(pixel[LightPass::DiffuseDirect].abs_diff_eq(power * r.diffuse, 1e-5));
    assert!(pixel[LightPass::GlossyDirect].abs_diff_eq(power * r.glossy, 1e-5));
    assert!(layers.group_pixel(0)[1].abs_diff_eq(power * r.value(), 1e-5));
    assert!(frame.linear().unwrap()[0].abs_diff_eq(pixel.beauty(), 1e-6));
}

#[test]
fn analytic_card_mis_and_terminal_estimates_agree() {
    let (m, p) = layered();
    let (mut s, c) = scene(m);
    s.lighting.areas.push(AreaLight::new(
        vec3(-1.4, 0., 1.),
        Vec3::X * 2.,
        -Vec3::Y * 1.3,
        Vec3::splat(5.),
    ));
    let render = |bounces| {
        let shot = PathTracer {
            samples: 8192,
            bounces,
            seed: 123,
        }
        .prepare(&s)
        .with_openpbr(0, p)
        .unwrap();
        let mut film = Frame::new(1, 1).unwrap();
        let layers = shot.render_lighting(&c, &mut film, None).unwrap();
        let value = film.linear().unwrap()[0];
        assert!(value.abs_diff_eq(layers.pixels()[0].beauty(), 1e-4));
        value
    };
    let a = render(0);
    let b = render(1);
    assert!(
        a.min_element() > 0.02 && (a / b).abs_diff_eq(Vec3::ONE, 0.03),
        "{a:?} vs {b:?}"
    );
}

#[test]
fn dye_absorbs_on_both_coating_paths() {
    let mat = Material {
        albedo: Vec3::ONE,
        base_ior: 1.,
        clearcoat: 1.,
        coat_ior: 1.,
        ..Default::default()
    };
    let dye = vec3(0.3, 0.64, 0.97);
    let finish = OpenPbr {
        coat_color: dye,
        ..Default::default()
    };
    for mu in [1., 0.5] {
        let bsdf = finish.bsdf(&mat, Vec3::Z, view(mu)).unwrap();
        let r = bsdf.evaluate(view(mu));
        assert!(r.diffuse.abs_diff_eq(dye.powf(1. / mu) * (mu / PI), 1e-6));
        assert_eq!(r.glossy, Vec3::ZERO);
    }
}

#[test]
fn caustic_receiver_splits_photons_by_the_layered_response() {
    use ironshot::{geometry, glam::Mat4, trace::Caustics};
    let (material, finish) = layered();
    let (mut scene, mut camera) = scene(material);
    camera.eye = vec3(4., 0., 0.8);
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(Vec3::Z, Vec3::ONE));
    let lens = geometry::cuboid(vec3(2., 2., 0.5)).unwrap();
    let glass = Material {
        base_ior: 1.,
        roughness: 0.,
        ..Material::glass()
    };
    scene.push(Instance::new(lens, glass).with_transform(Mat4::from_translation(Vec3::Z * 1.5)));
    let shot = PathTracer {
        samples: 1,
        bounces: 0,
        seed: 4,
    }
    .prepare(&scene)
    .with_openpbr(0, finish)
    .unwrap()
    .with_caustics(Caustics {
        photons: 2048,
        radius: 0.4,
        ..Default::default()
    });
    let mut film = Frame::new(1, 1).unwrap();
    let passes = shot.render_lighting(&camera, &mut film, None).unwrap();
    let pixel = passes.pixels()[0];
    let r = finish
        .bsdf(&material, Vec3::Z, camera.eye.normalize())
        .unwrap()
        .evaluate(Vec3::Z);
    let glow = pixel[LightPass::GlossyIndirect];
    let diffuse = pixel[LightPass::DiffuseIndirect];
    assert!(glow.min_element() > 0. && diffuse.min_element() > 0.);
    assert!((glow / (glow + diffuse)).abs_diff_eq(r.glossy / r.value(), 1e-4));
    assert!(pixel.beauty().abs_diff_eq(film.linear().unwrap()[0], 1e-5));
}

#[test]
fn invalid_bindings_are_rejected_explicitly() {
    let (s, _) = scene(Material::default());
    let tracer = PathTracer::default();
    let p = OpenPbr::default();
    assert_eq!(
        tracer.prepare(&s).with_openpbr(1, p).err(),
        Some(OpenPbrError::Instance)
    );
    let invalid = OpenPbr {
        fuzz_weight: f32::NAN,
        ..p
    };
    assert_eq!(
        tracer.prepare(&s).with_openpbr(0, invalid).err(),
        Some(OpenPbrError::Parameters)
    );
    let film = OpenPbr {
        thin_film: ThinFilm {
            weight: 1.,
            ..Default::default()
        },
        ..p
    };
    assert_eq!(
        tracer.prepare(&s).with_openpbr(0, film).err(),
        Some(OpenPbrError::MissingCoat)
    );
    assert_eq!(
        p.bsdf(&Material::glass(), Vec3::Z, Vec3::Z).err(),
        Some(OpenPbrError::Surface)
    );
    assert_eq!(
        p.bsdf(&Material::default(), Vec3::Z, -Vec3::Z).err(),
        Some(OpenPbrError::Direction)
    );
}

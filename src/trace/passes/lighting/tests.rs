use super::{LightPass::*, *};
use crate::{
    DirectionalLight, Instance, Material, Mesh, PathTracer, Projection, Scene, geometry,
    shading::{PunctualLight, Spot},
};
use glam::{Mat4, vec3};

fn setup() -> (Scene, Camera) {
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = vec3(0.2, 0.3, 0.4);
    scene.lighting.lights.clear();
    let camera = Camera {
        eye: 3.0 * Vec3::Z,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.001 },
        ..Default::default()
    };
    (scene, camera)
}

fn plane(half: f32, center: Vec3, material: Material) -> Instance {
    let vertices =
        [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| center + half * vec3(x, y, 0.));
    Instance::new(
        Mesh::new(vertices.to_vec(), vec![[0, 1, 2], [0, 2, 3]]).unwrap(),
        material,
    )
}

fn render(scene: &Scene, camera: &Camera, samples: u32, bounces: u32) -> LightSample {
    let prepared = PathTracer {
        samples,
        bounces,
        seed: 17,
    }
    .prepare(scene);
    let mut frame = Frame::new(1, 1).unwrap();
    let passes = prepared.render_lighting(camera, &mut frame, None).unwrap();
    let pixel = passes.pixels()[0];
    let beauty = frame.linear().unwrap()[0];
    assert!(
        pixel
            .beauty()
            .abs_diff_eq(beauty, 2e-5 * beauty.max_element().max(1.0)),
        "{pixel:?} vs {beauty:?}"
    );
    pixel
}

#[test]
fn emission_background_and_mixed_surface_lobes_are_separate() {
    let (mut scene, camera) = setup();
    assert_eq!(
        render(&scene, &camera, 1, 0)[Environment],
        scene.lighting.background
    );
    let mat = Material {
        emission: vec3(1.0, 0.0, 0.2),
        metallic: 0.3,
        clearcoat: 0.4,
        anisotropy: 0.6,
        ..Default::default()
    };
    scene.push(plane(2.0, Vec3::ZERO, mat));
    let light = DirectionalLight::new(vec3(-0.35, 0.2, 1.0), vec3(5., 3., 2.));
    scene.lighting.lights.push(light);
    let pixel = render(&scene, &camera, 1, 0);
    let response = |m: Material| {
        m.brdf(Vec3::Z, Vec3::Z, light.direction) * light.radiance * light.direction.z
    };
    let gloss = response(Material {
        transmission: 1.0,
        ..mat
    });
    assert_eq!(pixel[Environment], Vec3::ZERO);
    assert_eq!(pixel[Emission], mat.emission);
    assert!(pixel[GlossyDirect].abs_diff_eq(gloss, 1e-5));
    assert!(pixel[DiffuseDirect].abs_diff_eq(response(mat) - gloss, 1e-5));
    assert_eq!(pixel[DiffuseIndirect], Vec3::ZERO);
    assert_eq!(pixel[GlossyIndirect], Vec3::ZERO);
}

#[test]
fn secondary_receiver_changes_direct_light_into_indirect() {
    let (mut scene, camera) = setup();
    scene.push(plane(0.1, Vec3::ZERO, Material::default()));
    scene.push(plane(0.9, vec3(1.2, 0.0, 4.), Material::default()));
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(-Vec3::Z, Vec3::splat(8.)));
    let pixel = render(&scene, &camera, 1024, 1);
    assert_eq!(pixel[DiffuseDirect] + pixel[GlossyDirect], Vec3::ZERO);
    assert!(pixel[DiffuseIndirect].x > 0.0 && pixel[GlossyIndirect].x > 0.0);
    assert_eq!(pixel[Emission], Vec3::ZERO);
}

#[test]
fn glass_classifies_by_first_camera_interaction() {
    let (mut scene, camera) = setup();
    let glass = Material {
        base_ior: 1.0,
        roughness: 0.0,
        ..Material::glass()
    };
    let lamp = Material {
        emission: vec3(0.25, 1.0, 4.0),
        ..Default::default()
    };
    scene.push(plane(1.0, Vec3::ZERO, glass));
    scene.push(plane(1.0, -Vec3::Z, lamp));
    let open = render(&scene, &camera, 1, 1);
    assert_eq!(open[TransmissionDirect], lamp.emission);
    assert_eq!(open[Emission], Vec3::ZERO);
    scene.instances[0].mesh = geometry::cuboid(Vec3::ONE).unwrap().into();
    let closed = render(&scene, &camera, 1, 2);
    assert_eq!(closed[TransmissionIndirect], lamp.emission);
    assert_eq!(closed[TransmissionDirect], Vec3::ZERO);
}

#[test]
fn punctual_shadow_test_ends_at_the_light_and_spot_respects_its_cone() {
    let (mut scene, camera) = setup();
    let point = vec3(1.0, 0.0, 1.0);
    let mat = Material::default();
    let mut lamp = PunctualLight::point(point, Vec3::splat(8.0));
    lamp.spot = Some(Spot {
        direction: -point.normalize(),
        inner: 0.1,
        outer: 0.2,
    });
    scene.lighting.punctual.push(lamp);
    scene.push(plane(0.25, Vec3::ZERO, mat));
    scene.push(plane(0.25, 1.5 * point, mat));
    let pixel = render(&scene, &camera, 1, 0);
    let d = point.normalize();
    let expected = mat.brdf(Vec3::Z, Vec3::Z, d) * (4.0 * d.z);
    assert!(pixel.beauty().abs_diff_eq(expected, 1e-5));
    scene.lighting.punctual[0].spot.as_mut().unwrap().direction = -Vec3::Z;
    assert_eq!(render(&scene, &camera, 1, 0).beauty(), Vec3::ZERO);
    scene.lighting.punctual[0].spot = None;
    scene.push(plane(0.25, point * 0.5, mat));
    assert_eq!(render(&scene, &camera, 1, 0).beauty(), Vec3::ZERO);
}

#[test]
fn camera_inside_fog_separates_scattering_and_obeys_beer_visibility() {
    let (mut scene, camera) = setup();
    let glass = Material {
        base_ior: 1.0,
        scattering: 1.0,
        absorption: vec3(0., 0.5, 2.),
        ..Material::glass()
    };
    scene.push(Instance::new(
        geometry::cuboid(Vec3::splat(8.)).unwrap(),
        glass,
    ));
    scene
        .lighting
        .punctual
        .push(PunctualLight::point(3.5 * Vec3::Z, Vec3::ONE));
    // A point half a unit behind the eye. Integrate the single-scattering
    // term against the analytical inverse-square and phase factors.
    let mut reference = Vec3::ZERO;
    let dt = 7.0 / 4096.0;
    for i in 0..4096 {
        let t = (i as f32 + 0.5) * dt;
        let d = t + 0.5;
        let tr = (-(Vec3::ONE + glass.absorption) * (d + t)).exp();
        reference += tr * (dt / (4.0 * std::f32::consts::PI * d * d));
    }
    let direct = render(&scene, &camera, 1024, 0);
    assert!((direct[VolumeDirect] / reference).abs_diff_eq(Vec3::ONE, 0.01));
    assert_eq!(direct[VolumeIndirect], Vec3::ZERO);
    let multi = render(&scene, &camera, 1024, 2);
    assert!(multi[VolumeIndirect].x > 0.0);
    scene.push(plane(1.0, 3.25 * Vec3::Z, Material::default()));
    assert_eq!(render(&scene, &camera, 128, 0)[VolumeDirect], Vec3::ZERO);
}

#[test]
fn adaptive_spectral_image_matches_the_ordinary_beauty_buffer() {
    let (mut scene, mut camera) = setup();
    camera.projection = Projection::Orthographic { height: 2.0 };
    scene.lighting.ambient = Vec3::splat(0.12);
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(Vec3::ONE, Vec3::ONE));
    let glass = Material {
        abbe: 24.0,
        ..Material::glass()
    };
    scene.push(Instance::new(
        geometry::sphere(0.65, 32, 16).unwrap(),
        glass,
    ));
    let lamp = Material {
        emission: vec3(1.0, 0.7, 0.3),
        ..Material::default()
    };
    scene.push(
        plane(0.65, -1.0 * Vec3::Z, lamp).with_transform(Mat4::from_translation(0.6 * Vec3::X)),
    );
    let mut frame = Frame::new(24, 16).unwrap();
    let mut ordinary = frame.clone();
    ordinary.enable_linear();
    let tracer = PathTracer {
        samples: 32,
        bounces: 5,
        seed: 723,
    };
    let prepared = tracer.prepare(&scene);
    let adaptive = AdaptiveSampling::default();
    prepared.render_adaptive(&camera, &mut ordinary, adaptive);
    let layers = prepared
        .render_lighting(&camera, &mut frame, Some(adaptive))
        .unwrap();
    assert_eq!(frame.linear, ordinary.linear);
    assert_eq!(frame.rgba, ordinary.rgba);
    assert_eq!(frame.ids, ordinary.ids);
    assert!(
        layers
            .pixels
            .iter()
            .any(|p| p[TransmissionIndirect].x > 0.0)
    );
    for (pixel, &value) in layers.pixels.iter().zip(&ordinary.linear) {
        assert!(
            pixel.beauty().abs_diff_eq(value, 1e-5),
            "{pixel:?} vs {value:?}"
        );
    }
}

#[test]
fn shutter_accumulation_matches_alpha_weighted_supersampling() {
    use crate::Exposure;
    let (mut scene, mut camera) = setup();
    camera.projection = Projection::Orthographic { height: 2.0 };
    let lamp = Material {
        emission: vec3(0.1, 3.0, 1.0),
        ..Default::default()
    };
    scene.push(plane(0.55, Vec3::ZERO, lamp));
    let tracer = PathTracer {
        samples: 2,
        bounces: 0,
        seed: 3,
    };
    let mut frame = Frame::new(5, 3).unwrap();
    frame.enable_linear();
    let mut exposure = Exposure::new(&frame, 2).unwrap();
    let mut layers = LightPasses::new([5, 3]).unwrap();
    let taps = [(-0.4, 0.25), (0.25, 0.75)];
    exposure.render(
        &mut frame,
        &scene.lighting.clone(),
        taps.into_iter(),
        |x, target| {
            scene.instances[0].transform = Mat4::from_translation(Vec3::X * x);
            let sample = tracer
                .prepare(&scene)
                .render_lighting(&camera, target, None)
                .unwrap();
            target.holdout(|id| id == 0);
            layers
                .accumulate(&sample, target, if x < 0.0 { 0.25 } else { 0.75 })
                .unwrap();
        },
    );
    assert!(
        frame
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|c| c[3] > 0 && c[3] < 255)
    );
    for (pixel, &value) in layers.pixels().iter().zip(frame.linear().unwrap()) {
        assert!(pixel.beauty().abs_diff_eq(value, 1e-5));
    }
    assert!(
        LightPasses::new([6, 3])
            .unwrap()
            .accumulate(&layers, &frame, 1.0)
            .is_err()
    );
}

#[cfg(feature = "cycles")]
#[test]
fn multilayer_file_reconstructs_premultiplied_combined_and_protects_names() {
    use crate::trace::passes::{Multilayer, Passes, View};
    use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
    let (mut scene, mut camera) = setup();
    camera.projection = Projection::Orthographic { height: 2.0 };
    let mat = Material {
        emission: vec3(3.0, 1.0, 0.2),
        ..Default::default()
    };
    scene.push(plane(0.5, Vec3::ZERO, mat));
    scene
        .lighting
        .lights
        .push(DirectionalLight::new(Vec3::Z, Vec3::ONE));
    let mut frame = Frame::new(8, 8).unwrap();
    let mut groups = LightGroups::default();
    groups.assign("Key", LightSource::Directional(0)).unwrap();
    groups.assign("Backdrop", LightSource::Background).unwrap();
    let lights = PathTracer::default()
        .prepare(&scene)
        .render_grouped(&camera, &mut frame, None, &groups)
        .unwrap();
    frame.rgba[3] = 128;
    let data = Passes::render([8, 8], View::new(&scene, &camera), None, None, &[], 4).unwrap();
    let wrong_size = LightPasses::new([1, 1]).unwrap();
    let mut collision = Multilayer::new(&frame, &data).unwrap();
    collision.value("Combined_Key", |_| 1.).unwrap();
    assert!(collision.lighting(&lights).is_err());
    let mut output = Multilayer::new(&frame, &data).unwrap();
    assert!(output.lighting(&wrong_size).is_err());
    output.lighting(&lights).unwrap();
    assert!(output.value("TransInd", |_| 1.).is_err());
    assert!(output.color("Combined_Key", |_| Vec3::ZERO).is_err());
    assert!(output.lighting(&lights).is_err());
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("passes.exr");
    output.write(&path).unwrap();
    let image = read_first_flat_layer_from_file(&path).unwrap();
    let channel = |name: &str| {
        let target = format!("ViewLayer.{name}");
        let plane = image
            .layer_data
            .channel_data
            .list
            .iter()
            .find(|p| p.name.to_string() == target)
            .unwrap();
        let FlatSamples::F32(values) = &plane.sample_data else {
            panic!("non-float lighting channel")
        };
        values
    };
    for (component, c) in ["R", "G", "B"].into_iter().enumerate() {
        let combined = channel(&format!("Combined.{c}"));
        let mut grouped = vec![0.0; combined.len()];
        for (index, name) in groups.names().iter().enumerate() {
            let values = channel(&format!("Combined_{name}.{c}"));
            for (pixel, &value) in values.iter().enumerate() {
                let alpha = f32::from(frame.rgba()[pixel * 4 + 3]) / 255.0;
                assert_eq!(value, lights.group_pixel(pixel)[index][component] * alpha);
                grouped[pixel] += value;
            }
        }
        assert!(
            grouped
                .iter()
                .zip(combined)
                .all(|(a, b)| (a - b).abs() < 1e-5)
        );
        let mut sum = vec![0.0; combined.len()];
        for pass in LightPass::ALL {
            let values = channel(&format!("{}.{c}", pass.name()));
            for (dst, value) in sum.iter_mut().zip(values) {
                *dst += *value;
            }
        }
        for (s, value) in sum.into_iter().zip(combined) {
            assert!((s - value).abs() < 1e-5);
        }
    }
    assert!((channel("Env.R")[0] - 0.2 * 128.0 / 255.0).abs() < 1e-6);
    assert!(channel("Emit.R").iter().any(|&r| r > 0.0 && r < 3.0));
}

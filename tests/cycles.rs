#![cfg(all(feature = "cycles", not(target_arch = "wasm32")))]
use ironshot::{
    Camera, Frame, Instance, Material, Mesh, Projection, Renderer, Scene,
    cycles::{Cycles, Settings},
    demo, geometry,
    glam::{Vec2, Vec3},
    shading::AreaLight,
};

#[test]
fn missing_blender_returns_an_error_without_overwriting_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("frame.blend");
    std::fs::write(&path, b"existing").unwrap();
    let mut worker = Cycles::new(Settings {
        blender: dir.path().join("absent").into(),
        ..Settings::default()
    });
    let error = worker
        .save_blend(&demo::scene().unwrap(), &demo::camera(1.), [32, 32], &path)
        .unwrap_err();
    assert!(error.to_string().contains("IRONSHOT_BLENDER"));
    assert_eq!(std::fs::read(path).unwrap(), b"existing");
}

#[test]
#[ignore = "requires Blender 4.2+ on PATH or IRONSHOT_BLENDER"]
fn cycles_returns_linear_pixels_and_picks_across_multiple_jobs() {
    let mut worker = Cycles::new(Settings {
        samples: 8,
        denoise: false,
        transparent: true,
        ..Settings::default()
    });
    let mut scene = Scene::default();
    let id = scene.push(Instance::new(
        geometry::cuboid(Vec3::splat(2.)).unwrap(),
        Material {
            emission: Vec3::X * 4.,
            ..Default::default()
        },
    ));
    let mut frame = Frame::new(64, 48).unwrap();
    frame.enable_linear();
    let camera = Camera::default();
    worker.render_frame(&scene, &camera, &mut frame).unwrap();
    assert_eq!(frame.pick(32, 24).unwrap().id, id);
    assert_eq!(frame.rgba()[3], 0);
    assert!(frame.linear().unwrap()[24 * 64 + 32].x >= 3.9);
    scene.instances[0].material.emission = Vec3::Y * 4.;
    worker.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(frame.linear().unwrap()[24 * 64 + 32].y >= 3.9);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cube.blend");
    worker.save_blend(&scene, &camera, [64, 48], &path).unwrap();
    assert!(std::fs::metadata(path).unwrap().len() > 1024);
}

// Integrate one Lambertian receiver point using Ironshot's solid-angle PDF.
fn white_receiver(light: AreaLight) -> Vec3 {
    const N: u32 = 96;
    let mut sum = Vec3::ZERO;
    for y in 0..N {
        for x in 0..N {
            let uv = (Vec2::new(x as f32, y as f32) + 0.5) / N as f32;
            if let Some((dir, _, radiance, pdf)) = light.sample(Vec3::ZERO, uv) {
                sum += radiance * (dir.z / pdf);
            }
        }
    }
    sum / (std::f32::consts::PI * (N * N) as f32)
}

#[test]
#[ignore = "requires Blender 4.2+ on PATH or IRONSHOT_BLENDER"]
fn cycles_area_lights_match_ironshot_flux_sides_and_spread() {
    let mut worker = Cycles::new(Settings {
        samples: 64,
        bounces: 0,
        denoise: false,
        ..Settings::default()
    });
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    let plane = Mesh::new(
        vec![-Vec3::X - Vec3::Y, Vec3::X - Vec3::Y, Vec3::Y],
        vec![[0, 1, 2]],
    )
    .unwrap();
    scene.push(Instance::new(
        plane,
        Material {
            albedo: Vec3::ONE,
            base_ior: 1.0,
            roughness: 1.0,
            ..Default::default()
        },
    ));
    // A tiny patch of the receiver, viewed through the light itself.
    let camera = Camera {
        eye: Vec3::Z * 4.0,
        projection: Projection::Orthographic { height: 0.05 },
        ..Camera::default()
    };
    let mut frame = Frame::new(16, 16).unwrap();
    frame.enable_linear();
    let center = Vec3::Z * 3.0;
    let rgb = Vec3::new(4.0, 2.0, 1.0);
    let skew = Vec3::new(0.75, -1.0, 0.0);
    let ellipse = AreaLight::ellipse(center, Vec3::X, skew, rgb);
    let back = AreaLight {
        v: -skew,
        ..ellipse
    }
    .with_spread(1.2);
    let offset = Vec3::new(0.6, 0.6, 0.0);
    for light in [
        AreaLight::new(center, Vec3::X, -Vec3::Y, rgb),
        AreaLight::new(center, Vec3::X, skew, rgb).with_spread(1.2),
        ellipse,
        back,
        AreaLight {
            two_sided: true,
            ..back
        },
        // Off-axis, the azimuth of the principal diameters affects the result.
        AreaLight {
            center: center + offset,
            ..ellipse
        }
        .with_spread(0.62),
    ] {
        scene.lighting.areas = vec![light];
        worker.render_frame(&scene, &camera, &mut frame).unwrap();
        let pixels = frame.linear().unwrap();
        let measured = pixels.iter().copied().sum::<Vec3>() / pixels.len() as f32;
        let expected = white_receiver(light);
        assert!(
            (measured - expected)
                .abs()
                .cmple(expected * 0.04 + 0.0001)
                .all(),
            "{light:?}: expected {expected:?}, got {measured:?}"
        );
    }
}

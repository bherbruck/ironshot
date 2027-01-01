//! Bake a gimbal, two cameras and moving lights into one GLB. Render three
//! views from the decoded animation using only the CPU preview path.
//! cargo run --release --example gltf_scene -- gimbal.png

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, Projection, Rasterizer, Scene,
    export::TransformClip,
    geometry,
    glam::{Mat4, Vec3, vec2, vec3},
    import::{GltfCamera, GltfOptions},
    shading::{PunctualLight, Spot},
};
use std::{
    error::Error,
    f32::consts::{FRAC_PI_2, TAU},
    path::PathBuf,
    sync::Arc,
};

fn alloy(rgb: [u8; 3]) -> Material {
    Material {
        metallic: 0.62,
        roughness: 0.27,
        ..Material::srgb(rgb)
    }
}

fn gimbal() -> Result<Scene, Box<dyn Error>> {
    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.006, 0.012, 0.023);
    scene.lighting.ambient = vec3(0.14, 0.16, 0.20);
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(-0.7, 1., 0.4), vec3(2.9, 3.1, 3.4)),
        DirectionalLight::new(vec3(0.5, 0.3, -1.), vec3(2.5, 2.7, 3.3)),
    ];
    scene.lighting.punctual = vec![
        PunctualLight::point(vec3(-2., -2., 2.8), vec3(6., 20., 45.)),
        PunctualLight {
            position: Vec3::Z * 4.,
            intensity: vec3(110., 85., 61.),
            range: Some(9.),
            spot: Some(Spot {
                direction: Vec3::NEG_Z,
                inner: 0.25,
                outer: 0.67,
            }),
        },
    ];
    let shaft = Arc::new(geometry::cylinder(0.103, 0.74, 48)?);
    let cap = Arc::new(geometry::cylinder(0.07, 0.76, 48)?);
    for (r, swatch) in [
        (2.14, [210, 221, 232]),
        (1.59, [242, 117, 46]),
        (1.04, [149, 180, 209]),
    ] {
        let profile = [
            vec2(r - 0.10, -0.12),
            vec2(r - 0.075, -0.15),
            vec2(r + 0.07, -0.15),
            vec2(r + 0.10, -0.12),
            vec2(r + 0.10, 0.12),
            vec2(r + 0.07, 0.15),
            vec2(r - 0.075, 0.15),
            vec2(r - 0.10, 0.12),
            vec2(r - 0.10, -0.12),
        ];
        scene.push(Instance::new(
            geometry::lathe_profile(&profile, 144, 30.)?,
            alloy(swatch),
        ));
        scene.push(Instance::new(
            geometry::torus(r + 0.095, 0.029, 144, 12)?,
            alloy([20, 30, 43]),
        ));
        for _ in 0..2 {
            scene.push(Instance::new(shaft.clone(), alloy([68, 82, 96])));
            scene.push(Instance::new(cap.clone(), alloy([253, 158, 64])));
        }
    }
    scene.push(Instance::new(
        geometry::sphere(0.63, 112, 56)?,
        alloy([56, 93, 121]),
    ));
    scene.push(Instance::new(
        geometry::torus(0.63, 0.032, 128, 16)?,
        alloy([238, 140, 42]),
    ));
    Ok(scene)
}

fn pose(scene: &mut Scene, cameras: &mut [GltfCamera], phase: f32) {
    let angle = phase.fract() * TAU;
    let mut ring = Mat4::from_rotation_z(-0.42) * Mat4::from_rotation_x(0.4 + 1.2 * angle.sin());
    for (i, parts) in scene.instances[..18]
        .as_chunks_mut::<6>()
        .0
        .iter_mut()
        .enumerate()
    {
        let radius = 1.91 - i as f32 * 0.55;
        parts[0].transform = ring;
        parts[1].transform = ring;
        for (pair, sign) in parts[2..].as_chunks_mut::<2>().0.iter_mut().zip([-1., 1.]) {
            let pivot = ring
                * Mat4::from_translation(Vec3::X * radius * sign)
                * Mat4::from_rotation_z(FRAC_PI_2);
            pair[0].transform = pivot;
            pair[1].transform = pivot;
        }
        ring = ring * Mat4::from_rotation_x(1.1 + angle) * Mat4::from_rotation_y(FRAC_PI_2);
    }
    scene.instances[18].transform = ring;
    scene.instances[19].transform = ring;
    let key = &mut scene.lighting.punctual[1];
    key.position = vec3(3.8 * angle.cos(), 2.8, 3.8 * angle.sin());
    key.spot.as_mut().unwrap().direction = -key.position.normalize();
    cameras[0].camera.eye = vec3(3.1 * angle.sin(), 2.5, 7.9 + 0.4 * angle.cos());
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| "gimbal.png".into());
    let glb = path.with_extension("glb");
    let mut scene = gimbal()?;
    let mut cameras = [
        GltfCamera {
            name: Some("Dolly".into()),
            aspect_ratio: Some(1.),
            camera: Camera {
                projection: Projection::Perspective { fov_y: 0.62 },
                ..Camera::default()
            },
        },
        GltfCamera {
            name: Some("Plan".into()),
            aspect_ratio: Some(1.),
            camera: Camera {
                eye: Vec3::Y * 8.,
                up: Vec3::NEG_Z,
                projection: Projection::Orthographic { height: 5.2 },
                ..Camera::default()
            },
        },
    ];
    pose(&mut scene, &mut cameras, 0.);
    let mut clip = TransformClip::new_with_cameras(&scene, &cameras, 24)?;
    for i in 1..=48 {
        pose(&mut scene, &mut cameras, i as f32 / 48.);
        clip.push_with_cameras(&scene, &cameras)?;
    }
    std::fs::write(&glb, clip.glb()?)?;

    let mut model = GltfOptions {
        scene: Some(0),
        clip: Some(0),
    }
    .load(&glb)?;
    let mut renderer = Rasterizer::default();
    const SIDE: u32 = 560;
    let mut frame = Frame::new(SIDE * 2, SIDE * 2)?;
    let mut strip = image::RgbaImage::new(SIDE * 3, SIDE);
    for (i, (seconds, index)) in [(0., 0), (0.67, 0), (1.3, 1)].into_iter().enumerate() {
        model.try_pose(seconds)?;
        renderer.render(&model.scene, &model.cameras[index].camera, &mut frame);
        let tile = image::RgbaImage::from_raw(SIDE * 2, SIDE * 2, frame.rgba().to_vec()).unwrap();
        let tile =
            image::imageops::resize(&tile, SIDE, SIDE, image::imageops::FilterType::Lanczos3);
        image::imageops::replace(&mut strip, &tile, i as i64 * i64::from(SIDE), 0);
    }
    strip.save(&path)?;
    println!("Wrote {} and {}", glb.display(), path.display());
    Ok(())
}

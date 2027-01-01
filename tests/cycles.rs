#![cfg(all(feature = "cycles", not(target_arch = "wasm32")))]
use ironshot::{
    Camera, Frame, Instance, Material, Renderer, Scene,
    cycles::{Cycles, Settings},
    demo, geometry,
    glam::Vec3,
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

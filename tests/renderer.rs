//! Exercise renderer dispatch using only the API available to a host application.
use bloodshot::{
    Camera, Frame, Instance, Material, Mesh, PathTracer, Rasterizer, RenderError, Renderer, Scene,
    SceneError, glam::Vec3,
};

// A downstream renderer can publish bytes borrowed from a device readback.
struct Readback<'a>(&'a [u8]);

impl Renderer for Readback<'_> {
    fn render_frame(
        &mut self,
        _scene: &Scene,
        _camera: &Camera,
        frame: &mut Frame,
    ) -> Result<(), RenderError> {
        frame.replace_rgba(self.0)
    }
}

fn plate() -> (Scene, Camera) {
    let mesh = Mesh::new(
        vec![
            Vec3::new(-1., -1., 0.),
            Vec3::new(1., -1., 0.),
            Vec3::new(1., 1., 0.),
            Vec3::new(-1., 1., 0.),
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    )
    .unwrap()
    .with_faces(vec![73, 73])
    .unwrap();
    let mut scene = Scene::default();
    scene.push(Instance::new(mesh, Material::default()));
    let camera = Camera {
        eye: Vec3::Z * 2.,
        ..Camera::default()
    };
    (scene, camera)
}

#[test]
fn switch_backends_on_the_same_viewport() -> Result<(), RenderError> {
    let (scene, camera) = plate();
    let mut frame = Frame::new(2, 2).unwrap();
    frame.enable_linear();
    let pixels = [
        10, 128, 255, 255, 255, 0, 0, 128, 0, 255, 0, 255, 0, 0, 255, 255,
    ];
    let mut readback = Readback(&pixels);
    let external: &mut dyn Renderer = &mut readback;
    let mut preview = Rasterizer::default();
    let mut trace = PathTracer::default();
    let passes: [&mut dyn Renderer; 2] = [&mut preview, &mut trace];
    for pass in passes {
        pass.render_frame(&scene, &camera, &mut frame)?;
        let hit = frame.pick(0, 0).unwrap();
        assert_eq!((hit.id, hit.face), (scene.instances[0].id, 73));
        assert!(hit.depth.is_finite());

        external.render_frame(&scene, &camera, &mut frame)?;
        assert_eq!(frame.rgba(), pixels);
        assert_eq!(frame.pick(0, 0), None);
        assert_eq!(frame.world_at(&camera, 0, 0), None);
        assert_eq!(frame.ids(), &[0; 4]);
        assert_eq!(frame.faces(), &[0; 4]);
        assert_eq!(frame.depth(), &[f32::INFINITY; 4]);
        let linear = frame.linear().unwrap();
        // Reference sRGB values on both sides of the transfer-function knee.
        assert!(linear[0].abs_diff_eq(Vec3::new(0.00303527, 0.2158605, 1.), 1e-6));
        assert_eq!(&linear[1..], &[Vec3::X, Vec3::Y, Vec3::Z]);
    }
    Ok(())
}

#[test]
fn builtins_reject_invalid_scene_and_camera() {
    let (scene, camera) = plate();
    let mut invalid_scene = scene.clone();
    invalid_scene.instances[0].id = 0;
    let invalid_camera = Camera {
        eye: camera.target,
        ..camera
    };
    let mut frame = Frame::new(2, 2).unwrap();
    let mut preview = Rasterizer::default();
    let mut trace = PathTracer::default();
    let passes: [&mut dyn Renderer; 2] = [&mut preview, &mut trace];
    for pass in passes {
        assert!(matches!(
            pass.render_frame(&invalid_scene, &camera, &mut frame),
            Err(RenderError::Scene(SceneError::Id(0)))
        ));
        assert!(matches!(
            pass.render_frame(&scene, &invalid_camera, &mut frame),
            Err(RenderError::Camera)
        ));
    }
}

#[test]
fn malformed_readback_leaves_the_last_frame_intact() -> Result<(), RenderError> {
    let (scene, camera) = plate();
    let mut frame = Frame::new(3, 2).unwrap();
    Rasterizer::default().render_frame(&scene, &camera, &mut frame)?;
    let original = frame.clone();
    for bytes in [0, 23, 25] {
        assert!(matches!(
            frame.replace_rgba(&[0; 25][..bytes]),
            Err(RenderError::BufferSize { expected: 24, actual }) if actual == bytes
        ));
        assert_eq!(frame.rgba(), original.rgba());
        assert_eq!(frame.ids(), original.ids());
        assert_eq!(frame.faces(), original.faces());
        assert_eq!(frame.depth(), original.depth());
    }
    frame.replace_rgba(&[255; 24])?;
    assert!(frame.linear().is_none());
    Ok(())
}

#[test]
fn custom_backend_can_supply_all_planes() {
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    let output = frame.planes_mut();
    output.rgba.copy_from_slice(&[10, 20, 30, 255]);
    output.ids[0] = 123;
    output.faces[0] = 456;
    output.depth[0] = 0.5;
    output.linear.unwrap()[0] = Vec3::splat(2.);
    let hit = frame.pick(0, 0).unwrap();
    assert_eq!((hit.id, hit.face, hit.depth), (123, 456, 0.5));
    assert_eq!(frame.linear().unwrap()[0], Vec3::splat(2.));
}

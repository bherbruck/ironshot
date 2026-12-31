use bloodshot::{
    Camera, Exposure, Frame, Instance, Material, Mesh, MeshError, PathTracer, Rasterizer, Scene,
    SceneError,
    cad::{CadSpace, UpAxis},
    demo,
    glam::{DVec3, Mat4, Vec3},
};

#[test]
fn cad_labels_and_positions_survive_both_passes() {
    let origin = DVec3::new(1e9, -1e9, 1e9);
    let space = CadSpace {
        origin,
        up: UpAxis::Z,
    };
    let positions = [[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]];
    let mesh = space
        .mesh(
            positions.map(|p| (origin + DVec3::from_array(p)).to_array()),
            [[0., 0., 1.]; 4],
            &[[0, 1, 2], [0, 2, 3]],
            &[87, 87],
        )
        .unwrap();
    let mut scene = Scene::default();
    let id = scene.push(Instance::new(mesh, Material::default()));
    let cam = Camera {
        eye: Vec3::Y * 4.,
        up: Vec3::NEG_Z,
        near: 1.,
        far: 8.,
        ..Default::default()
    };
    for cam in [cam, cam.orthographic()] {
        let mut frame = Frame::new(81, 81).unwrap();
        let mut trace = frame.clone();
        Rasterizer::default().render(&scene, &cam, &mut frame);
        PathTracer {
            samples: 1,
            bounces: 0,
            seed: 0,
        }
        .prepare(&scene)
        .render(&cam, &mut trace);
        for f in [&frame, &trace] {
            let hit = f.pick(40, 40).unwrap();
            assert_eq!((hit.id, hit.face), (id, 87));
            assert!(
                space
                    .model_point(f.world_at(&cam, 40, 40).unwrap())
                    .distance(origin)
                    < 1e-5
            );
            assert_eq!(f.pick(81, 0), None);
            assert_eq!(f.pick(0, 0), None);
        }
        assert_eq!(frame.ids(), trace.ids());
        assert_eq!(frame.faces(), trace.faces());
    }
}

#[test]
fn backward_seek_reuses_buffers_without_history() {
    let mut scene = demo::scene().unwrap();
    scene.validate().unwrap();
    let mut frame = Frame::new(240, 135).unwrap();
    let camera = demo::camera(frame.aspect());
    let mut pass = Rasterizer::default();
    let mut draw = |phase, target: &mut Frame| {
        demo::animate(&mut scene, phase);
        pass.render(&scene, &camera, target);
    };
    draw(0.13, &mut frame);
    let original = frame.clone();
    draw(0.5, &mut frame);
    assert_ne!(frame.rgba(), original.rgba());
    draw(0.13, &mut frame);
    assert_eq!(frame.rgba(), original.rgba());
    assert_eq!(frame.depth(), original.depth());
    assert_eq!(frame.ids(), original.ids());
    assert_eq!(frame.faces(), original.faces());
}

#[test]
fn shutter_accumulates_radiance_before_grading() {
    let mut frame = Frame::new(3, 1).unwrap();
    frame.enable_linear();
    let mut exposure = Exposure::new(&frame, 2).unwrap();
    let mut pass = Rasterizer::default();
    let mut scene = Scene::default();
    let lighting = scene.lighting.clone();
    exposure.render(
        &mut frame,
        &lighting,
        [(0., 0.75), (8., 0.25)].into_iter(),
        |brightness, f| {
            scene.lighting.background = Vec3::splat(brightness);
            pass.render(&scene, &Camera::default(), f);
        },
    );
    assert_eq!(frame.linear().unwrap(), &[Vec3::splat(2.); 3]);
    assert_eq!(&frame.rgba()[..4], &lighting.rgba(Vec3::splat(2.)));
}

#[test]
fn invalid_buffers_and_poses_are_rejected() {
    assert!(Frame::new(0, 1).is_err());
    assert_eq!(
        Mesh::new(vec![Vec3::X], vec![[0, 0, 1]]).unwrap_err(),
        MeshError::Index(0)
    );
    let mut scene = Scene::default();
    let mesh = bloodshot::geometry::cuboid(Vec3::ONE).unwrap();
    let id = scene.push(Instance::new(mesh, Material::default()).with_transform(Mat4::ZERO));
    assert_eq!(scene.validate(), Err(SceneError::Transform(id)));
    scene.instances[0].transform = Mat4::IDENTITY;
    scene.instances.push(scene.instances[0].clone());
    assert_eq!(scene.validate(), Err(SceneError::Id(id)));
}

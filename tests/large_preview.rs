//! The nearest hit and coplanar tie order must survive a CPU batch boundary.
use ironshot::{
    Camera, Frame, Instance, Material, Mesh, Rasterizer, Scene,
    glam::{Vec3, vec3},
};

fn render(count: usize) -> Frame {
    let mut scene = Scene::default();
    let face = |x: f32, z: f32, copies| {
        Mesh::new(
            vec![
                vec3(x - 0.38, -0.5, z),
                vec3(x + 0.38, -0.5, z),
                vec3(x, 0.5, z),
            ],
            vec![[0, 1, 2]; copies],
        )
        .unwrap()
    };
    scene.push(Instance::new(face(-0.45, 0., count), Material::steel()));
    scene.push(Instance::new(face(-0.45, 0., 1), Material::copper()));
    scene.push(Instance::new(face(0.45, 0., 1), Material::steel()));
    scene.push(Instance::new(face(0.45, 0.1, 1), Material::copper()));
    let camera = Camera {
        eye: Vec3::Z * 3.,
        ..Camera::default()
    };
    let mut frame = Frame::new(16, 16).unwrap();
    frame.enable_linear();
    Rasterizer::default().render_transparent(&scene, &camera, &mut frame);
    frame
}

#[test]
fn full_detail_preview_retains_depth_picking_and_color() {
    let reference = render(1);
    assert!(reference.ids().contains(&1));
    assert!(reference.ids().contains(&4));
    let dense = render(131_072);
    assert_eq!(dense.ids(), reference.ids());
    assert_eq!(dense.depth(), reference.depth());
    assert_eq!(dense.faces(), reference.faces());
    assert_eq!(dense.rgba(), reference.rgba());
    assert_eq!(dense.linear(), reference.linear());
}

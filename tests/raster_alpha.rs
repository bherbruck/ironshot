//! Independent analytic color, visibility and projection checks.
use ironshot::{
    AlphaMode, Camera, Frame, Instance, Material, Mesh, Projection, Rasterizer, Scene,
    glam::{Vec2, Vec3, vec3},
    texture::{Filter, Texture, TextureMap, TextureSet},
};

fn camera() -> Camera {
    Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 2. },
        near: 1.,
        far: 5.,
        ..Default::default()
    }
}

fn studio() -> Scene {
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.lights.clear();
    scene.lighting.background = vec3(1., 2., 4.);
    scene.lighting.exposure = -1.;
    scene
}

fn mesh(p: [Vec3; 4], face: u32) -> Mesh {
    // Opposite windings exercise the shared-edge rule.
    Mesh::new(p.to_vec(), vec![[0, 1, 2], [0, 3, 2]])
        .unwrap()
        .with_faces(vec![face; 2])
        .unwrap()
        .with_uvs(vec![Vec2::Y, Vec2::ONE, Vec2::X, Vec2::ZERO])
        .unwrap()
}

fn sheet(face: u32, z: f32, slope: f32, emission: Vec3, opacity: f32) -> Instance {
    let p = [
        vec3(-1., -1., z - slope),
        vec3(1., -1., z + slope),
        vec3(1., 1., z + slope),
        vec3(-1., 1., z - slope),
    ];
    Instance::new(
        mesh(p, face),
        Material {
            emission,
            opacity,
            alpha_mode: AlphaMode::Blend,
            ..Material::default()
        },
    )
}

fn map(alpha: &[u8]) -> TextureSet {
    let bytes = alpha.iter().flat_map(|&a| [255, 255, 255, a]).collect();
    let texture = Texture::from_rgba8(alpha.len() as u32, 1, bytes).unwrap();
    let mut base_color = TextureMap::new(texture);
    base_color.filter = Filter::Nearest;
    TextureSet {
        base_color: Some(base_color),
        ..Default::default()
    }
}

fn compare(a: &Frame, b: &Frame) {
    assert_eq!(a.rgba(), b.rgba());
    assert_eq!(a.linear(), b.linear());
    assert_eq!(a.ids(), b.ids());
    assert_eq!(a.faces(), b.faces());
    assert_eq!(a.depth(), b.depth());
}

#[test]
fn intersecting_sheets_swap_order_inside_each_triangle() {
    let mut scene = studio();
    let red = scene.push(sheet(81, 0., 1., Vec3::X * 4., 0.5));
    scene.push(sheet(36, -1.5, 0., Vec3::Z, 1.));
    scene.push(sheet(64, -1.75, 0., Vec3::splat(100.), 0.9));
    let green = scene.push(sheet(95, 0., -1., Vec3::Y * 2., 0.25));
    scene.validate().unwrap();
    let render = |scene: &Scene, workers| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
            .install(|| {
                let mut frame = Frame::new(64, 64).unwrap();
                frame.enable_linear();
                Rasterizer::default().render(scene, &camera(), &mut frame);
                frame
            })
    };
    let frame = render(&scene, 1);
    for y in 0..64 {
        for x in 0..64 {
            let hit = frame.pick(x, y).unwrap();
            let (id, face, rgb) = if x < 32 {
                (green, 95, vec3(1.5, 0.5, 0.375))
            } else {
                (red, 81, vec3(2., 0.25, 0.375))
            };
            let z = ((x as f32 + 0.5) / 32. - 1.).abs();
            assert_eq!((hit.id, hit.face), (id, face));
            assert_eq!(hit.depth, 0.5 - z * 0.25);
            assert_eq!(frame.linear().unwrap()[(y * 64 + x) as usize], rgb);
            assert_eq!(hit.rgba, scene.lighting.rgba(rgb));
            assert!((frame.world_at(&camera(), x, y).unwrap().z - z).abs() < 1e-6);
        }
    }
    scene.instances.reverse();
    compare(&frame, &render(&scene, 4));
}

#[test]
fn transparent_backdrop_uses_straight_color_and_clears_reused_planes() {
    let mut scene = studio();
    scene.push(sheet(9, 0., 0., Vec3::Y, 0.5));
    let front = scene.push(sheet(7, 1., 0., Vec3::X * 4., 0.5));
    let mut frame = Frame::new(67, 35).unwrap();
    frame.enable_linear();
    let mut raster = Rasterizer::default();
    raster.render(&scene, &camera(), &mut frame);
    let center = 17 * 67 + 33;
    let expected = vec3(2., 0.25, 0.) + scene.lighting.background * 0.25;
    assert_eq!(frame.linear().unwrap()[center], expected);
    assert_eq!(
        frame.pick(33, 17).unwrap().rgba,
        scene.lighting.rgba(expected)
    );
    raster.render_transparent(&scene, &camera(), &mut frame);
    let pixel = frame.pick(33, 17).unwrap();
    let straight = vec3(2., 0.25, 0.) / 0.75;
    let mut rgba = scene.lighting.rgba(straight);
    rgba[3] = 191;
    assert_eq!(pixel.id, front);
    assert_eq!(pixel.rgba, rgba);
    assert_eq!(frame.linear().unwrap()[center], straight);
    assert_eq!(&frame.rgba()[..4], &[0; 4]);
    assert_eq!(frame.linear().unwrap()[0], Vec3::ZERO);
    for part in &mut scene.instances {
        part.material.opacity = 0.;
    }
    raster.render_transparent(&scene, &camera(), &mut frame);
    assert!(frame.rgba().iter().all(|&c| c == 0));
    assert!(frame.ids().iter().all(|&i| i == 0));
    assert!(frame.faces().iter().all(|&i| i == 0));
    assert!(frame.depth().iter().all(|&z| z == f32::INFINITY));
    assert!(frame.linear().unwrap().iter().all(|&p| p == Vec3::ZERO));
}

#[test]
fn base_color_alpha_controls_coverage_picks_and_cutoff_equality() {
    let mut scene = studio();
    let mut back = sheet(13, 0., 0., Vec3::Z, 0.).with_textures(map(&[0]));
    back.material.alpha_mode = AlphaMode::Opaque;
    let back = scene.push(back);
    let texels = [0, 127, 128, 255];
    let mut front = sheet(29, 1., 0., Vec3::X, 0.5).with_textures(map(&texels));
    front.material.alpha_mode = AlphaMode::Mask { cutoff: 64. / 255. };
    let front = scene.push(front);
    let mut frame = Frame::new(4, 4).unwrap();
    frame.enable_linear();
    let mut raster = Rasterizer::default();
    raster.render(&scene, &camera(), &mut frame);
    assert_eq!(&frame.ids()[..4], &[back, back, front, front]);
    assert_eq!(&frame.faces()[..4], &[13, 13, 29, 29]);
    assert_eq!(&frame.depth()[..4], &[0.5, 0.5, 0.25, 0.25]);
    assert_eq!(
        &frame.linear().unwrap()[..4],
        &[Vec3::Z, Vec3::Z, Vec3::X, Vec3::X]
    );
    scene.instances[1].material.alpha_mode = AlphaMode::Blend;
    raster.render_transparent(&scene, &camera(), &mut frame);
    assert_eq!(&frame.ids()[..4], &[back, front, front, front]);
    for (x, texel) in texels.iter().enumerate() {
        let a = *texel as f32 / 510.;
        assert!(frame.linear().unwrap()[x].abs_diff_eq(vec3(a, 0., 1. - a), 1e-6));
        assert_eq!(frame.rgba()[4 * x + 3], 255);
    }
}

#[test]
fn exact_depth_ties_keep_submission_order_across_passes() {
    let mut scene = studio();
    let first = scene.push(sheet(1, 0., 0., Vec3::X, 0.5));
    scene.push(sheet(2, 0., 0., Vec3::Y, 0.5));
    let mut mask = sheet(3, 0., 0., Vec3::Z, 1.).with_textures(map(&[255]));
    mask.material.alpha_mode = AlphaMode::Mask { cutoff: 0.5 };
    let masked = scene.push(mask);
    let solid = scene.push(sheet(4, 0., 0., Vec3::ONE, 1.));
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    let mut raster = Rasterizer::default();
    raster.render(&scene, &camera(), &mut frame);
    assert_eq!(frame.ids(), &[first]);
    assert_eq!(frame.linear().unwrap(), &[vec3(0.5, 0.25, 0.25)]);
    scene.instances.swap(0, 2);
    raster.render(&scene, &camera(), &mut frame);
    assert_eq!(frame.ids(), &[masked]);
    assert_eq!(frame.linear().unwrap(), &[Vec3::Z]);
    scene.instances.reverse();
    raster.render(&scene, &camera(), &mut frame);
    assert_eq!(frame.ids(), &[solid]);
    assert_eq!(frame.linear().unwrap(), &[Vec3::ONE]);
}

#[test]
fn clipped_perspective_opacity_matches_an_analytic_ray_plane_intersection() {
    let mut cam = camera();
    cam.near = 2.;
    cam.projection = Projection::Perspective {
        fov_y: std::f32::consts::FRAC_PI_2,
    };
    let mut scene = studio();
    let mut plane = sheet(0, 0., 0., Vec3::X, 1.);
    // z = x spans both clip planes. Normalized U = (x + 3) / 5.
    plane.mesh = mesh(
        [
            vec3(-3., -6., -3.),
            vec3(2., -6., 2.),
            vec3(2., 6., 2.),
            vec3(-3., 6., -3.),
        ],
        71,
    )
    .into();
    let texels = [0, 42, 83, 127, 169, 211, 255, 14];
    scene.push(plane.with_textures(map(&texels)));
    let mut frame = Frame::new(100, 100).unwrap();
    Rasterizer::default().render_transparent(&scene, &cam, &mut frame);
    for y in 0..100 {
        for x in 0..100 {
            let k = (x as f32 + 0.5) / 50. - 1.;
            let distance = 3. / (1. + k);
            let pixel = frame.pick(x, y);
            if (2.0..=5.0).contains(&distance) {
                let hit = pixel.unwrap();
                let u = (distance * k + 3.) / 5.;
                assert_eq!(hit.face, 71);
                assert_eq!(hit.rgba[3], texels[(u * 8.) as usize]);
            } else {
                assert!(pixel.is_none());
            }
        }
    }
}

#[test]
fn hundreds_of_layers_retain_the_full_depth_distribution() {
    let mut scene = studio();
    scene.lighting.background = Vec3::Z;
    for i in 0..257 {
        scene.push(sheet(i, i as f32 / 256., 0., Vec3::X, 1. / 256.));
    }
    let mut frame = Frame::new(3, 3).unwrap();
    frame.enable_linear();
    Rasterizer::default().render(&scene, &camera(), &mut frame);
    let remaining = (255f64 / 256.).powi(257) as f32;
    let expected = vec3(1. - remaining, 0., remaining);
    for &linear in frame.linear().unwrap() {
        assert!(linear.abs_diff_eq(expected, 1e-6));
    }
    assert!(frame.faces().iter().all(|&label| label == 256));
}

#[test]
fn very_bright_backlight_survives_deep_stacks_and_partial_strips() {
    let mut scene = studio();
    scene.lighting.background = Vec3::splat(2f32.powi(80));
    for i in 0..80 {
        scene.push(sheet(i, i as f32 / 80., 0., Vec3::ZERO, 0.5));
    }
    let mut frame = Frame::new(240, 35).unwrap();
    frame.enable_linear();
    let camera = Camera {
        projection: Projection::Orthographic {
            height: 2. / frame.aspect(),
        },
        ..camera()
    };
    // Each layer halves the light. 1 - accumulated alpha would underflow
    // well before all 80 layers, even using double precision.
    Rasterizer::default().render(&scene, &camera, &mut frame);
    assert!(frame.linear().unwrap().iter().all(|&rgb| rgb == Vec3::ONE));
    assert!(frame.faces().iter().all(|&label| label == 79));
}

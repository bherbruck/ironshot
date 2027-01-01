#![cfg(all(feature = "gpu", not(target_arch = "wasm32")))]

use ironshot::{
    Camera, Frame, Instance, Material, Mesh, Projection, Rasterizer, Renderer, Scene,
    glam::{Mat4, Vec2, Vec3, vec3},
    gpu::{GpuRenderer, trace::GpuPathTracer},
    shading::AlphaMode::{self, Blend, Mask, Opaque},
    texture::{Filter, Texture, TextureMap, TextureSet},
};
use std::sync::Arc;

fn stage(height: f32) -> (Scene, Camera, Arc<Mesh>) {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.background = Vec3::ZERO;
    scene.lighting.ambient = Vec3::ZERO;
    let camera = Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height },
        ..Camera::default()
    };
    let mesh = Mesh::new(
        vec![
            vec3(-1., -1., 0.),
            vec3(1., -1., 0.),
            vec3(1., 1., 0.),
            vec3(-1., 1., 0.),
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    )
    .unwrap()
    .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y])
    .unwrap();
    (scene, camera, Arc::new(mesh))
}

fn sheet(mesh: &Arc<Mesh>, z: f32, color: Vec3, mode: AlphaMode, opacity: f32) -> Instance {
    let m = Material {
        albedo: Vec3::ZERO,
        base_ior: 1.,
        emission: color,
        opacity,
        alpha_mode: mode,
        ..Material::default()
    };
    Instance::new(mesh.clone(), m).with_transform(Mat4::from_translation(Vec3::Z * z))
}

fn striped(alpha: [u8; 2]) -> TextureSet {
    let data = alpha.into_iter().flat_map(|a| [255, 255, 255, a]).collect();
    let mut map = TextureMap::new(Texture::from_rgba8(2, 1, data).unwrap());
    map.filter = Filter::Nearest;
    TextureSet {
        base_color: Some(map),
        ..Default::default()
    }
}

fn frame() -> Frame {
    let mut f = Frame::new(32, 16).unwrap();
    f.enable_linear();
    f
}

fn mean(f: &Frame) -> (Vec3, f32) {
    let mut sum = Vec3::ZERO;
    let mut alpha = 0.;
    for (color, pixel) in f.linear().unwrap().iter().zip(f.rgba().as_chunks::<4>().0) {
        let a = f32::from(pixel[3]) / 255.;
        alpha += a;
        sum += *color * a;
    }
    (sum / alpha.max(1.), alpha / f.ids().len() as f32)
}

#[test]
#[ignore = "requires a GPU"]
fn preview_composites_before_grading_and_picks_the_nearest_visible_sheet() {
    let (mut scene, camera, mesh) = stage(0.8);
    let red = scene.push(sheet(&mesh, 1., Vec3::X, Blend, 0.5));
    let green = scene.push(sheet(&mesh, 0., Vec3::Y, Blend, 0.75));
    scene.push(sheet(&mesh, -1., Vec3::Z, Opaque, 0.).with_textures(striped([0, 0])));
    let mut preview = GpuRenderer::headless().unwrap();
    let mut actual = frame();
    let mut cpu = Rasterizer::default();
    let mut reference = frame();
    let mut compare = |scene: &Scene, transparent: bool| {
        preview.transparent = transparent;
        preview.render_frame(scene, &camera, &mut actual).unwrap();
        if transparent {
            cpu.render_transparent(scene, &camera, &mut reference);
        } else {
            cpu.render(scene, &camera, &mut reference);
        }
        assert_eq!(actual.ids(), reference.ids());
        for (a, b) in actual
            .linear()
            .unwrap()
            .iter()
            .zip(reference.linear().unwrap())
        {
            assert!(a.abs_diff_eq(*b, 0.002), "{a} vs {b}");
        }
        for (a, b) in actual.rgba().iter().zip(reference.rgba()) {
            assert!(a.abs_diff(*b) <= 2, "graded {a} vs {b}");
        }
        actual.clone()
    };
    let f = compare(&scene, false);
    assert!(mean(&f).0.abs_diff_eq(vec3(0.5, 0.375, 0.125), 0.001));
    scene.instances.reverse();
    assert_eq!(f.rgba(), compare(&scene, false).rgba());
    scene.instances[0].visible = false;
    let f = compare(&scene, true);
    assert_eq!(f.rgba()[3], 223);
    assert_eq!(f.ids()[0], red);
    let front = &mut scene.instances[2];
    front.material.alpha_mode = Mask { cutoff: 0.25 };
    front.textures = Some(Arc::new(striped([0, 128])));
    front.transform *= Mat4::from_scale(vec3(-1., 1., 1.));
    let f = compare(&scene, true);
    assert_eq!((f.ids()[4], f.ids()[26]), (red, green));
    assert!(f.depth()[4] < f.depth()[26]);
    scene.instances[1].visible = false;
    let f = compare(&scene, true);
    assert!(f.pick(26, 0).is_none());
    assert_eq!(&f.rgba()[104..108], &[0; 4]);
    scene.instances[2].material.alpha_mode = Opaque;
    assert!(compare(&scene, true).ids().iter().all(|&id| id == red));
}

#[test]
#[ignore = "requires a GPU"]
fn preview_sorts_crossings_per_pixel_and_preserves_picks_across_tiles() {
    let (mut scene, camera, mesh) = stage(0.8);
    let red = scene
        .push(sheet(&mesh, 0., Vec3::X, Blend, 0.5).with_transform(Mat4::from_rotation_y(0.5)));
    let green = scene
        .push(sheet(&mesh, 0., Vec3::Y, Blend, 0.5).with_transform(Mat4::from_rotation_y(-0.5)));
    let blue = scene.push(sheet(&mesh, -1., Vec3::Z, Opaque, 1.));
    let mut preview = GpuRenderer::headless().unwrap();
    let mut cpu = Rasterizer::default();
    let mut actual = frame();
    let mut reference = frame();
    for transparent in [false, true] {
        preview.transparent = transparent;
        if transparent {
            scene.instances[2].visible = false;
            cpu.render_transparent(&scene, &camera, &mut reference);
        } else {
            cpu.render(&scene, &camera, &mut reference);
        }
        preview.render_frame(&scene, &camera, &mut actual).unwrap();
        assert_eq!(actual.ids(), reference.ids());
        assert_eq!((actual.ids()[0], actual.ids()[31]), (red, green));
        for (i, &color) in actual.linear().unwrap().iter().enumerate() {
            assert!(color.abs_diff_eq(reference.linear().unwrap()[i], 0.001));
            assert!((actual.depth()[i] - reference.depth()[i]).abs() < 1e-5);
            assert_eq!(
                actual.rgba()[4 * i + 3],
                if transparent { 191 } else { 255 }
            );
        }
        scene.instances.swap(0, 1);
        let original = actual.clone();
        preview.render_frame(&scene, &camera, &mut actual).unwrap();
        assert_eq!(actual.ids(), original.ids());
        assert_eq!(actual.rgba(), original.rgba());
    }
    // The opaque plane slices both sheets in half. The transparent
    // fragments behind it must not contribute. Four full-screen triangle
    // bounds exceed one 64 MiB tile. Check both sides of the scissor edge.
    scene.instances[2].visible = true;
    scene.instances[2].transform = Mat4::IDENTITY;
    let mut large = Frame::new(1024, 601).unwrap();
    large.enable_linear();
    preview.render_frame(&scene, &camera, &mut large).unwrap();
    for (i, &color) in large.linear().unwrap().iter().enumerate() {
        let (front, id) = if i % 1024 < 512 {
            (Vec3::X, red)
        } else {
            (Vec3::Y, green)
        };
        assert_eq!(large.ids()[i], id, "pixel {i}");
        assert!(
            color.abs_diff_eq((front + Vec3::Z) * 0.5, 0.001),
            "pixel {i} = {color}"
        );
    }
    scene.instances[2].transform = Mat4::from_translation(Vec3::Z);
    preview.render_frame(&scene, &camera, &mut actual).unwrap();
    assert!(actual.ids().iter().all(|&id| id == blue));
}

#[test]
#[ignore = "requires a GPU"]
fn preview_keeps_deep_stacks_and_breaks_coplanar_ties_in_submission_order() {
    let (mut scene, camera, mesh) = stage(0.8);
    let front = scene.push(sheet(&mesh, 0., Vec3::X, Blend, 0.25));
    for _ in 0..64 {
        scene.push(sheet(&mesh, 0., Vec3::Y, Blend, 1. / 64.));
    }
    let rear = scene.push(sheet(&mesh, 0., Vec3::Z, Blend, 1.));
    let mut preview = GpuRenderer::headless().unwrap();
    preview.transparent = true;
    let mut actual = frame();
    let through = 0.75 * (63. / 64_f32).powi(64);
    for (color, id) in [
        (vec3(0.25, 0.75 - through, through), front),
        (Vec3::Z, rear),
    ] {
        preview.render_frame(&scene, &camera, &mut actual).unwrap();
        assert!(actual.ids().iter().all(|&v| v == id));
        assert!(
            actual
                .linear()
                .unwrap()
                .iter()
                .all(|v| v.abs_diff_eq(color, 0.001))
        );
        scene.instances.reverse();
    }
}

fn trace_layers(tracer: &mut GpuPathTracer) {
    let (mut scene, camera, mesh) = stage(0.8);
    let front = scene.push(
        sheet(&mesh, 1., Vec3::X, Mask { cutoff: 0.25 }, 0.5)
            .with_textures(striped([0, 128]))
            .with_transform(Mat4::from_translation(Vec3::Z) * Mat4::from_scale(vec3(-1., 1., 1.))),
    );
    let rear = scene.push(sheet(&mesh, 0., Vec3::Y, Blend, 0.5));
    let mut f = frame();
    tracer.samples = 128;
    tracer.render_frame(&scene, &camera, &mut f).unwrap();
    assert_eq!((f.ids()[4], f.ids()[26]), (front, rear));
    assert!(f.linear().unwrap()[4].abs_diff_eq(Vec3::X, 0.001));
    // The green sheet can reflect a tiny amount from the red emitter.
    assert!(f.linear().unwrap()[26].x < 0.001);
    scene.instances[0].material.alpha_mode = Blend;
    scene.instances[0].textures = Some(Arc::new(striped([128, 128])));
    tracer.render_progressive(&scene, &camera, &mut f).unwrap();
    assert_eq!(tracer.accumulated_samples(), 128);
    // The foreground has coverage 0.5 * 128/255. The second sheet is
    // visible on half of all rays that pass the first one.
    let p = 64. / 255.;
    let expected = vec3(p, 0.5 * (1. - p), 0.);
    let (rgb, a) = mean(&f);
    eprintln!("RGB {rgb}, expected {expected}");
    assert!(rgb.abs_diff_eq(expected, 0.01));
    assert_eq!(a, 1.);
    tracer.transparent = true;
    tracer.render_progressive(&scene, &camera, &mut f).unwrap();
    assert_eq!(tracer.accumulated_samples(), 128);
    tracer.render_progressive(&scene, &camera, &mut f).unwrap();
    let progressive = f.clone();
    let (rgb, a) = mean(&f);
    assert!((a - expected.element_sum()).abs() < 0.01);
    assert!(rgb.abs_diff_eq(expected / expected.element_sum(), 0.01));
    assert!(f.ids().iter().all(|&id| id == front));
    tracer.samples = 256;
    tracer.render_frame(&scene, &camera, &mut f).unwrap();
    assert_eq!(progressive.rgba(), f.rgba());
    assert_eq!(progressive.linear(), f.linear());
    for inst in &mut scene.instances {
        inst.material.opacity = 0.;
    }
    tracer.render_progressive(&scene, &camera, &mut f).unwrap();
    assert!(f.ids().iter().all(|&id| id == 0));
    assert!(f.rgba().iter().all(|&v| v == 0));
    tracer.transparent = false;
}

fn trace_shadows(tracer: &mut GpuPathTracer) {
    let (mut scene, camera, mesh) = stage(0.04);
    let m = Material {
        base_ior: 1.,
        albedo: Vec3::ONE,
        roughness: 1.,
        ..Default::default()
    };
    scene.push(Instance::new(mesh.clone(), m));
    let dir = vec3(0.6, 0., 0.8);
    scene
        .lighting
        .lights
        .push(ironshot::DirectionalLight::new(dir, Vec3::ONE));
    let expected = m.brdf(Vec3::Z, Vec3::Z, dir) * dir.z;
    scene.push(
        sheet(&mesh, 1., Vec3::ZERO, Mask { cutoff: 0.5 }, 1.)
            .with_textures(striped([0, 0]))
            .with_transform(
                Mat4::from_translation(vec3(0.75, 0., 1.)) * Mat4::from_scale(Vec3::splat(0.2)),
            ),
    );
    let mut f = frame();
    tracer.samples = 128;
    for (mode, alpha, gain) in [
        (Mask { cutoff: 0.5 }, 0, 1.),
        (Mask { cutoff: 0.5 }, 128, 0.),
        (Blend, 64, 191. / 255.),
    ] {
        scene.instances[1].material.alpha_mode = mode;
        scene.instances[1].textures = Some(Arc::new(striped([alpha, alpha])));
        tracer.render_frame(&scene, &camera, &mut f).unwrap();
        let (color, _) = mean(&f);
        assert!(
            color.abs_diff_eq(expected * gain, 0.003),
            "shadow {color}, expected {}",
            expected * gain
        );
    }
}

fn trace_emitter(tracer: &mut GpuPathTracer) {
    let (mut scene, camera, mesh) = stage(0.03);
    let diffuse = Material {
        base_ior: 1.,
        albedo: Vec3::ONE,
        roughness: 1.,
        ..Default::default()
    };
    scene.push(Instance::new(mesh.clone(), diffuse));
    // A small lamp behind the camera has projected solid angle A/r².
    // The receiver sees both light samples and occasional BSDF hits.
    scene.push(
        sheet(&mesh, 4., Vec3::splat(100.), Blend, 0.5)
            .with_textures(striped([128, 128]))
            .with_transform(
                Mat4::from_translation(Vec3::Z * 4.) * Mat4::from_scale(Vec3::splat(0.1)),
            ),
    );
    let mut f = frame();
    tracer.samples = 64;
    tracer.render_frame(&scene, &camera, &mut f).unwrap();
    let expected = 100. * 0.04 / (16. * std::f32::consts::PI) * (64. / 255.);
    assert!(mean(&f).0.abs_diff_eq(Vec3::splat(expected), 0.0003));
    scene.instances[1].material.alpha_mode = Mask { cutoff: 0.5 };
    tracer.render_frame(&scene, &camera, &mut f).unwrap();
    assert_eq!(mean(&f).0, Vec3::ZERO);
}

#[test]
#[ignore = "requires a GPU"]
fn stochastic_coverage_masks_shadows_and_progressive_alpha() {
    let mut preferred = GpuPathTracer::headless_with_ray_query(128, 0).unwrap();
    let mut portable = GpuPathTracer::from_device(
        preferred.device().clone(),
        preferred.queue().clone(),
        128,
        0,
    )
    .unwrap();
    trace_layers(&mut portable);
    trace_shadows(&mut portable);
    trace_emitter(&mut portable);
    if preferred.uses_ray_query() {
        eprintln!("Testing native ray queries");
        trace_layers(&mut preferred);
        trace_shadows(&mut preferred);
        trace_emitter(&mut preferred);
    }
}

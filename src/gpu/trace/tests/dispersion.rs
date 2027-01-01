use super::*;
use crate::{Mesh, Projection};
use glam::vec3;

fn glass(ior: f32, abbe: f32) -> Material {
    Material {
        base_ior: ior,
        abbe,
        roughness: 0.,
        ..Material::glass()
    }
}

// Normally incident rays cross a 30° wedge. Beyond the tilted surface
// they travel 1.2 units along -Z to the outer boundary and 5.8 more to
// the slit. Setting the outer index to 1 removes the surrounding glass.
fn slopes(inner: f32, outer: f32) -> (f32, f32) {
    let angle = 30_f32.to_radians();
    let bend = (inner / outer * angle.sin()).asin() - angle;
    (bend.tan(), (outer * bend.sin()).asin().tan())
}

fn fixture(inner: Material, outer: Option<Material>) -> (Scene, Camera) {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::ZERO;
    let block = geometry::cuboid(vec3(2., 1.5, 1.6)).unwrap();
    let mut points = block.positions().to_vec();
    for p in &mut points {
        if p.z < 0. {
            p.z += 30_f32.to_radians().tan() * p.x;
        }
    }
    let wedge = Mesh::new(points, block.indices().to_vec()).unwrap();
    scene.push(Instance::new(wedge, inner));
    if let Some(shell) = outer {
        scene.push(Instance::new(
            geometry::cuboid(vec3(6., 3., 4.)).unwrap(),
            shell,
        ));
    }
    let (a, b) = slopes(inner.base_ior, outer.map_or(1., |m| m.base_ior));
    let slit = geometry::cuboid(vec3(0.04, 2., 0.001)).unwrap();
    let white = Material {
        emission: Vec3::ONE,
        albedo: Vec3::ZERO,
        base_ior: 1.,
        ..Material::default()
    };
    scene.push(
        Instance::new(slit, white).with_transform(Mat4::from_translation(vec3(
            -1.2 * a - 5.8 * b,
            0.,
            -7.8,
        ))),
    );
    let camera = Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.01 },
        ..Camera::default()
    };
    (scene, camera)
}

// Integrate the apparent center of the white slit against each triangular
// response, independently of the shader's Monte Carlo wavelength sampler.
fn prediction(inner: Material, outer: Option<Material>) -> Vec3 {
    let (a0, b0) = slopes(inner.base_ior, outer.map_or(1., |m| m.base_ior));
    let mut result = Vec3::ZERO;
    for (band, peak) in [625., 545., 465.].into_iter().enumerate() {
        let mut total = 0.;
        let mut center = 0.;
        for i in -256..=256 {
            let u = i as f32 / 256.;
            let nm = peak + 80. * u;
            let (a, b) = slopes(inner.ior_at(nm), outer.map_or(1., |m| m.ior_at(nm)));
            // The tilted exit changes both the apparent position and width.
            let scale = (1. - 30_f32.to_radians().tan() * a).recip();
            let x = (1.2 * (a - a0) + 5.8 * (b - b0)) * scale;
            let w = (1. - u.abs()) * scale;
            center += x * w;
            total += w;
        }
        result[band] = 79.5 + 100. * center / total;
    }
    result
}

fn centroid(frame: &Frame) -> Vec3 {
    let mut flux = Vec3::ZERO;
    let mut position = Vec3::ZERO;
    for (x, &rgb) in frame.linear().unwrap().iter().enumerate() {
        assert!(rgb.is_finite() && rgb.min_element() >= 0.);
        flux += rgb;
        position += x as f32 * rgb;
    }
    assert!(flux.min_element() > 2., "flux={flux}");
    position / flux
}

#[test]
#[ignore = "requires a GPU"]
fn prism_and_nested_glass_follow_snell_at_one_wavelength_per_band() {
    check_prism(GpuPathTracer::headless(256, 2).unwrap());
}

pub(super) fn check_prism(mut tracer: GpuPathTracer) {
    tracer.seed = 107;
    let mut frame = Frame::new(160, 1).unwrap();
    frame.enable_linear();
    let clear = glass(1.6, 0.);
    let (mut scene, camera) = fixture(clear, None);
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(!tracer.world.as_ref().unwrap().dispersive);
    let control = frame.clone();
    assert!(centroid(&frame).abs_diff_eq(Vec3::splat(79.5), 0.25));
    assert!(
        frame
            .linear()
            .unwrap()
            .iter()
            .all(|c| c.x == c.y && c.y == c.z)
    );

    let prism = glass(1.6, 24.);
    scene.instances[0].material = prism;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert!(tracer.world.as_ref().unwrap().dispersive);
    assert_eq!(tracer.accumulated_samples(), 256);
    assert_eq!(frame.ids(), control.ids());
    assert_eq!(frame.depth(), control.depth());
    let actual = centroid(&frame);
    let predicted = prediction(prism, None);
    eprintln!("Prism centroids in pixels: measured {actual}, predicted {predicted}");
    assert!(actual.abs_diff_eq(predicted, 0.5));
    assert!(actual.z > actual.y + 8. && actual.y > actual.x + 5.);

    let all = frame.clone();
    tracer.samples = 128;
    tracer.render_frame(&scene, &camera, &mut frame).unwrap();
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(frame.linear(), all.linear());
    tracer.samples = 256;
    scene.instances[0].material = clear;
    tracer
        .render_progressive(&scene, &camera, &mut frame)
        .unwrap();
    assert_eq!(frame.linear(), control.linear());
    assert!(!tracer.world.as_ref().unwrap().dispersive);

    // A different outer glass bends each ray again on exit. Matching
    // inner and outer glasses should erase the wedge's deviation entirely.
    tracer.bounces = 4;
    for outer in [glass(1.4, 60.), prism] {
        let (nested, camera) = fixture(prism, Some(outer));
        tracer.render_frame(&nested, &camera, &mut frame).unwrap();
        let actual = centroid(&frame);
        let predicted = prediction(prism, Some(outer));
        eprintln!("Nested prism centroids: measured {actual}, predicted {predicted}");
        assert!(actual.abs_diff_eq(predicted, 0.5));
    }
}

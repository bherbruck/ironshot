//! Compare the two path tracers to projected solid angles, not to one another.
use ironshot::{
    Camera, Frame, Instance, Material, Mesh, PathTracer, Projection, Renderer, Scene,
    glam::Vec3,
    shading::{AreaLight, AreaShape},
};
use std::f32::consts::{FRAC_PI_2, FRAC_PI_3, FRAC_PI_4, PI};

const HEIGHT: f32 = 2.0;
const COLOR: Vec3 = Vec3::new(1.0, 0.5, 1.75);
const SAMPLES: u32 = 512;

// The camera sits between the emitter and the white receiver. An orthographic
// crop averages independent paths at essentially the same surface point.
fn measure(renderer: &mut dyn Renderer, light: AreaLight, mirror: bool) -> Vec3 {
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::ZERO;
    scene.lighting.lights.clear();
    scene.lighting.areas.push(light);
    let mesh = Mesh::new(
        vec![
            Vec3::new(-2., -1., 0.),
            Vec3::new(2., -1., 0.),
            Vec3::new(0., 2., 0.),
        ],
        vec![[0, 1, 2]],
    )
    .unwrap();
    let white = Material {
        albedo: Vec3::ONE,
        base_ior: 1.,
        metallic: if mirror { 1. } else { 0. },
        roughness: if mirror { 0. } else { 1. },
        ..Default::default()
    };
    scene.push(Instance::new(mesh, white));
    let camera = Camera {
        eye: if mirror {
            Vec3::new(-0.5, 0., 1.)
        } else {
            Vec3::Z
        },
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.0001 },
        ..Default::default()
    };
    let mut frame = Frame::new(4, 4).unwrap();
    frame.enable_linear();
    renderer.render_frame(&scene, &camera, &mut frame).unwrap();
    let pixels = frame.linear().unwrap();
    pixels.iter().copied().sum::<Vec3>() / pixels.len() as f32
}

fn check(label: &str, measured: Vec3, factor: f32) {
    let expected = COLOR * factor;
    let tolerance = (factor * 0.025).max(0.0005);
    assert!(
        (measured / COLOR).abs_diff_eq(Vec3::splat(factor), tolerance),
        "{label}: measured {measured:?}, expected {expected:?} (gain tolerance {tolerance})"
    );
}

fn disk(offset: f32, radius: f32) -> AreaLight {
    AreaLight::ellipse(
        Vec3::new(offset, 0., HEIGHT),
        Vec3::X * (2. * radius),
        -Vec3::Y * (2. * radius),
        COLOR,
    )
}

fn projected_solid_angles(renderer: &mut dyn Renderer) {
    // For on-axis normal viewing with IOR 1 the remaining Schlick edge
    // correction is below 1e-5 here. Use a Lambert receiver as the reference.
    let radius = 1.5;
    let round = disk(0., radius);
    assert_eq!(round.shape, AreaShape::Ellipse);
    check(
        "disk",
        measure(renderer, round, false),
        radius * radius / (HEIGHT * HEIGHT + radius * radius),
    );

    // Rotated semiaxes and known total flux. Integrating h²/(π |p|⁴)
    // over a centered ellipse gives ab / sqrt((a²+h²)(b²+h²)).
    let (a, b) = (2.4_f32, 0.6_f32);
    let center = Vec3::Z * HEIGHT;
    let u = Vec3::new(0.8, 0.6, 0.) * (2. * a);
    let v = Vec3::new(0.6, -0.8, 0.) * (2. * b);
    let ellipse = AreaLight::ellipse_from_flux(center, u, v, COLOR * (PI * PI * a * b));
    let x = a.hypot(HEIGHT);
    let y = b.hypot(HEIGHT);
    check(
        "ellipse",
        measure(renderer, ellipse, false),
        a * b / (x * y),
    );

    let rectangle = AreaLight::new(center, u, v, COLOR);
    assert_eq!(rectangle.shape, AreaShape::Rectangle);
    assert_eq!(rectangle.spread, PI);
    let projected = (a / x * (b / x).atan() + b / y * (a / y).atan()) * (2. / PI);
    check("rectangle", measure(renderer, rectangle, false), projected);
}

// For a 90° beam, integrate over receiver directions, not light samples.
// At polar angle t the rays cut a circle of radius h tan(t) on the emitter
// plane. The cosine rule gives the fraction of that circle inside the disk.
fn off_axis_beam(offset: f64, radius: f64) -> f32 {
    use std::f64::consts::{FRAC_PI_4, PI};
    let steps = 8192;
    let dt = FRAC_PI_4 / f64::from(steps);
    let mut sum = 0.;
    for i in 0..steps {
        let t = (f64::from(i) + 0.5) * dt;
        let rho = f64::from(HEIGHT) * t.tan();
        let cosine = (rho * rho + offset * offset - radius * radius) / (2. * rho * offset);
        let fraction = cosine.clamp(-1., 1.).acos() / PI;
        let gain = (1. - t.tan()) / (1. - FRAC_PI_4);
        sum += (2. * t).sin() * fraction * gain;
    }
    (sum * dt) as f32
}

fn beam_profile(renderer: &mut dyn Renderer) {
    // Covering the entire cone gives unit integrated response, independent
    // of the shape of the emitting area outside the cone.
    let full = disk(0., HEIGHT).with_spread(FRAC_PI_2);
    check("full beam", measure(renderer, full, false), 1.);
    // The projected cone covers less than one millionth of this panel.
    // Uniform panel sampling almost never finds the illuminated region.
    let spot = disk(0.4, HEIGHT).with_spread(0.1_f32.to_radians());
    check("tenth of a degree", measure(renderer, spot, false), 1.);
    // The cone axis passes through the edge, so the receiver sees half
    // the beam up to a small correction for curvature and pixel jitter.
    let edge = disk(HEIGHT, HEIGHT).with_spread(1_f32.to_radians());
    check("grazing beam", measure(renderer, edge, false), 0.5);
    let side = 2. * HEIGHT / 3_f32.sqrt();
    let square =
        AreaLight::new(full.center, Vec3::X * side, -Vec3::Y * side, COLOR).with_spread(FRAC_PI_3);
    check(
        "60 degree square beam",
        measure(renderer, square, false),
        1.,
    );
    for offset in [0.5, 1.65] {
        let light = disk(offset, 0.9).with_spread(FRAC_PI_2);
        check(
            &format!("offset {offset}"),
            measure(renderer, light, false),
            off_axis_beam(f64::from(offset), 0.9),
        );
    }
    let outside = disk(3., 0.9).with_spread(FRAC_PI_2);
    assert_eq!(measure(renderer, outside, false), Vec3::ZERO);
}

fn reflection(renderer: &mut dyn Renderer) {
    // The mirror ray hits (1,0,2), where tan(theta) = 1/2. Almost all
    // energy comes from BSDF paths, so this also tests emission on ray hits.
    let mut light = disk(1., 1.).with_spread(FRAC_PI_2);
    check(
        "mirror",
        measure(renderer, light, true),
        0.5 / (1. - FRAC_PI_4),
    );
    // Keep the mirror ray inside the bounding square but outside the disk.
    // The minimum GGX slope of 0.001 leaves a small nonzero tail.
    light.center += Vec3::new(0.85, 0.85, 0.);
    check("clipped corner", measure(renderer, light, true), 0.);
}

#[test]
fn direct_and_mis_match_analytic_form_factors() {
    for bounces in [0, 1] {
        let mut tracer = PathTracer {
            samples: SAMPLES,
            bounces,
            seed: 42,
        };
        projected_solid_angles(&mut tracer);
        beam_profile(&mut tracer);
    }
}

#[test]
fn reflected_disk_has_a_round_boundary_and_directional_radiance() {
    reflection(&mut PathTracer {
        samples: SAMPLES,
        bounces: 1,
        seed: 42,
    });
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[test]
#[ignore = "requires a GPU"]
fn gpu_direct_mis_and_reflections_match_analytic_references() {
    let mut tracer = ironshot::gpu::trace::GpuPathTracer::headless(SAMPLES, 0).unwrap();
    for bounces in [0, 1] {
        tracer.bounces = bounces;
        projected_solid_angles(&mut tracer);
        beam_profile(&mut tracer);
    }
    reflection(&mut tracer);
}

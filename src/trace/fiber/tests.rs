use super::*;
use crate::{
    Camera, DirectionalLight, Frame, Material, PathTracer, Projection, Scene,
    geometry::{self, StrandOptions, StrandPoint, StrandProfile},
    trace::passes::{LightGroups, LightPass, LightSource},
};
use glam::{Mat4, vec3};

fn test_scene(profile: StrandProfile, second: bool) -> (Scene, Camera) {
    let line = |z| {
        [-0.5, 0.5].map(|y| StrandPoint {
            position: vec3(0., y, z),
            radius: 0.1,
        })
    };
    let a = line(0.);
    let b = line(-0.65);
    let mut strands = vec![a.as_slice()];
    if second {
        strands.push(b.as_slice());
    }
    let mesh = geometry::strands(
        &strands,
        StrandOptions {
            profile,
            steps: 1,
            ..Default::default()
        },
    )
    .unwrap();
    let mut scene = Scene::default();
    scene.lighting.lights = vec![
        DirectionalLight::new(Vec3::Z, Vec3::X),
        DirectionalLight::new(-Vec3::Z, Vec3::Y),
    ];
    scene.lighting.ambient = Vec3::ZERO;
    scene.push(Instance::new(mesh, Material::default()));
    let cam = Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.00001 },
        ..Default::default()
    };
    (scene, cam)
}

#[test]
fn direct_front_and_backlighting_work_on_tubes_and_ribbons() {
    let fiber = Fiber {
        tilt: 0.,
        ..Default::default()
    };
    let kernel = fiber.scattering(Vec3::Y, Vec3::Z, 0.).unwrap();
    let front = kernel.evaluate(Vec3::Z).value * Vec3::X;
    let back = kernel.evaluate(-Vec3::Z).value * Vec3::Y;
    let mut groups = LightGroups::default();
    groups.assign("Front", LightSource::Directional(0)).unwrap();
    groups.assign("Back", LightSource::Directional(1)).unwrap();
    for profile in [
        StrandProfile::Tube { sides: 12 },
        StrandProfile::Ribbon {
            columns: 3,
            crown: 0.,
        },
    ] {
        let (scene, camera) = test_scene(profile, false);
        let mut frame = Frame::new(1, 1).unwrap();
        let scene = PathTracer {
            samples: 8,
            bounces: 0,
            seed: 2,
        }
        .prepare(&scene)
        .with_fiber(0, fiber)
        .unwrap();
        let passes = scene
            .render_grouped(&camera, &mut frame, None, &groups)
            .unwrap();
        let pixel = passes.pixels()[0];
        let beauty = frame.linear().unwrap()[0];
        assert!(
            beauty.abs_diff_eq(front + back, 1e-4),
            "{beauty:?} vs {front:?}+{back:?}"
        );
        assert!(pixel.beauty().abs_diff_eq(beauty, 1e-5));
        assert!(pixel[LightPass::GlossyDirect].abs_diff_eq(front, 1e-4));
        assert!(pixel[LightPass::TransmissionDirect].abs_diff_eq(back, 1e-4));
        assert!(passes.group_pixel(0)[1].abs_diff_eq(front, 1e-4));
        assert!(passes.group_pixel(0)[2].abs_diff_eq(back, 1e-4));
    }
}

#[test]
fn transmission_skips_exactly_one_exit_and_retains_neighbour_shadows() {
    let (scene, camera) = test_scene(StrandProfile::Tube { sides: 8 }, true);
    let mut frame = Frame::new(1, 1).unwrap();
    let prepared = PathTracer {
        samples: 4,
        bounces: 0,
        seed: 0,
    }
    .prepare(&scene)
    .with_fiber(0, Fiber::default())
    .unwrap();
    let passes = prepared.render_lighting(&camera, &mut frame, None).unwrap();
    let pixel = passes.pixels()[0];
    assert_eq!(pixel[LightPass::TransmissionDirect], Vec3::ZERO);
    assert!(pixel[LightPass::GlossyDirect].x > 0.);
}

#[test]
fn terminal_fibre_dome_respects_opaque_and_partial_sky_blockers() {
    let (mut scene, camera) = test_scene(StrandProfile::Tube { sides: 12 }, false);
    scene.lighting.lights.clear();
    let sky = vec3(0.8, 0.4, 0.2);
    scene.lighting.ambient = sky;
    // The camera and guide are both inside the box. Every direction
    // leaving the guide crosses exactly one wall on its way to the sky.
    scene.push(Instance::new(
        geometry::cuboid(Vec3::splat(12.)).unwrap(),
        Material::default(),
    ));
    let clear = Fiber {
        absorption: Vec3::ZERO,
        ..Default::default()
    };
    let tracer = PathTracer {
        samples: 64,
        bounces: 0,
        seed: 14,
    };
    let mut frame = Frame::new(1, 1).unwrap();
    let mut groups = LightGroups::default();
    groups.assign("Sky", LightSource::Environment).unwrap();
    for opacity in [1., 0.75, 0.] {
        let wall = &mut scene.instances[1].material;
        if opacity < 1. {
            wall.alpha_mode = crate::shading::AlphaMode::Blend;
        }
        wall.opacity = opacity;
        let passes = tracer
            .prepare(&scene)
            .with_fiber(0, clear)
            .unwrap()
            .render_grouped(&camera, &mut frame, None, &groups)
            .unwrap();
        let expected = sky * (1. - opacity);
        assert!(frame.linear().unwrap()[0].abs_diff_eq(expected, 1e-5));
        assert!(passes.pixels()[0].beauty().abs_diff_eq(expected, 1e-5));
        assert!(passes.group_pixel(0)[1].abs_diff_eq(expected, 1e-5));
    }
}

#[test]
fn continuation_preserves_clear_fibre_energy_and_group_reconstruction() {
    let (mut scene, camera) = test_scene(StrandProfile::Tube { sides: 16 }, false);
    scene.lighting.ambient = vec3(0.7, 0.35, 0.12);
    scene.lighting.lights.clear();
    scene.instances[0].transform = Mat4::from_rotation_z(0.72);
    let mut frame = Frame::new(1, 1).unwrap();
    let mut groups = LightGroups::default();
    groups.assign("Sky", LightSource::Environment).unwrap();
    let clear = Fiber {
        absorption: Vec3::ZERO,
        ..Default::default()
    };
    let scene = PathTracer {
        samples: 64,
        bounces: 2,
        seed: 0,
    }
    .prepare(&scene)
    .with_fiber(0, clear)
    .unwrap();
    let passes = scene
        .render_grouped(&camera, &mut frame, None, &groups)
        .unwrap();
    let beauty = frame.linear().unwrap()[0];
    assert!(beauty.abs_diff_eq(vec3(0.7, 0.35, 0.12), 1e-5));
    assert!(passes.pixels()[0].beauty().abs_diff_eq(beauty, 1e-5));
    assert!(passes.group_pixel(0)[1].abs_diff_eq(beauty, 1e-5));
    assert!(passes.pixels()[0][LightPass::TransmissionDirect].x > 0.5);
}

#[test]
fn hdr_light_and_fibre_sampling_share_one_normalized_estimate() {
    let (mut scene, camera) = test_scene(StrandProfile::Tube { sides: 6 }, false);
    scene.lighting.lights.clear();
    let sky = vec3(1.5, 0.7, 0.3);
    let hdri = crate::shading::Hdri::new(4, 2, vec![sky; 8]).unwrap();
    scene.lighting.hdri = Some(hdri.into());
    let mut frame = Frame::new(1, 1).unwrap();
    let fiber = Fiber {
        absorption: Vec3::ZERO,
        ..Fiber::default()
    };
    let shot = PathTracer {
        samples: 4096,
        bounces: 1,
        seed: 5,
    }
    .prepare(&scene)
    .with_fiber(0, fiber)
    .unwrap();
    let passes = shot.render_lighting(&camera, &mut frame, None).unwrap();
    let pixel = passes.pixels()[0];
    let beauty = frame.linear().unwrap()[0];
    assert!(beauty.abs_diff_eq(sky, 0.015), "{beauty:?}");
    assert!(pixel.beauty().abs_diff_eq(beauty, 1e-4));
    assert!(pixel[LightPass::GlossyDirect].x > 0.);
    assert!(pixel[LightPass::TransmissionDirect].x > 0.);
}

#[test]
fn binding_rejects_unrelated_geometry_and_unavailable_indices() {
    let mut scene = Scene::default();
    scene.push(Instance::new(
        geometry::cuboid(Vec3::ONE).unwrap(),
        Material::default(),
    ));
    let tracer = PathTracer::default();
    assert!(matches!(
        tracer.prepare(&scene).with_fiber(0, Fiber::default()),
        Err(FiberError::Geometry)
    ));
    assert!(matches!(
        tracer.prepare(&scene).with_fiber(1, Fiber::default()),
        Err(FiberError::Instance)
    ));
}

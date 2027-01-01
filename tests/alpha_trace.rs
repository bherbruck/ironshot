//! End-to-end CPU coverage, compositing, shadows and sampling.
use ironshot::{
    AlphaMode, Camera, DirectionalLight, Frame, Instance, Material, Mesh, PathTracer, Projection,
    Scene, geometry,
    glam::{Mat4, Vec2, Vec3, vec3},
    texture::{Filter, Texture, TextureMap, TextureSet},
    trace::{
        AdaptiveSampling, Bvh, Caustics,
        passes::{LightPass, Passes, View},
    },
};
use rayon::ThreadPoolBuilder;

fn scene() -> Scene {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::Z;
    scene
}

fn camera() -> Camera {
    Camera {
        eye: Vec3::Z * 3.0,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.001 },
        ..Default::default()
    }
}

fn tracer(samples: u32, bounces: u32) -> PathTracer {
    PathTracer {
        samples,
        bounces,
        seed: 93,
    }
}

fn plane(z: f32, mat: Material) -> Instance {
    let positions = [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| vec3(x, y, z));
    let mesh = Mesh::new(positions.to_vec(), vec![[0, 1, 2], [0, 2, 3]])
        .unwrap()
        .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y])
        .unwrap();
    Instance::new(mesh, mat)
}

fn blend(opacity: f32) -> Material {
    Material {
        opacity,
        alpha_mode: AlphaMode::Blend,
        ..Default::default()
    }
}

fn lamp(z: f32, emission: Vec3, opacity: f32) -> Instance {
    // Smooth panels at zero bounces provide exactly their emission.
    plane(
        z,
        Material {
            emission,
            transmission: 1.,
            base_ior: 1.,
            roughness: 0.,
            ..blend(opacity)
        },
    )
}

fn pixel(scene: &Scene, samples: u32, bounces: u32) -> Vec3 {
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    tracer(samples, bounces).render(scene, &camera(), &mut frame);
    frame.linear().unwrap()[0]
}

fn alpha_map() -> TextureSet {
    let mut map = TextureMap::new(
        Texture::from_rgba8(2, 1, vec![255, 255, 255, 0, 255, 255, 255, 128]).unwrap(),
    );
    map.filter = Filter::Nearest;
    TextureSet {
        base_color: Some(map),
        ..Default::default()
    }
}

#[test]
fn texture_cutoff_controls_picking_geometry_and_beauty() {
    let mut s = scene();
    let mut card = lamp(0.5, Vec3::X, 1.0).with_textures(alpha_map());
    card.material.alpha_mode = AlphaMode::Mask {
        cutoff: 128.0 / 255.0,
    };
    let front = s.push(card);
    let back = s.push(lamp(0., Vec3::Y, 1.));
    let mut cam = camera();
    cam.projection = Projection::Orthographic { height: 1.0 };
    let mut frame = Frame::new(2, 1).unwrap();
    let lights = tracer(1, 0)
        .prepare(&s)
        .render_lighting(&cam, &mut frame, None)
        .unwrap();
    assert_eq!(frame.ids(), &[back, front]);
    assert_eq!(frame.linear().unwrap(), &[Vec3::Y, Vec3::X]);
    assert!(frame.depth()[0] > frame.depth()[1]);
    assert_eq!(lights.pixels()[0][LightPass::Emission], Vec3::Y);
    let data = Passes::render([2, 1], View::new(&s, &cam), None, None, &[], 1).unwrap();
    for (i, id) in [back, front].into_iter().enumerate() {
        assert_eq!(data.surfaces()[i].part, id);
        assert_eq!(data.coverage()[i].0[0], (id, 1.0));
    }
}

#[test]
fn blend_composites_against_backdrop_or_resolves_straight_film() {
    let mut s = scene();
    let id = s.push(lamp(0., Vec3::X * 2., 0.25));
    let mut frame = Frame::new(1, 1).unwrap();
    let prepared = tracer(1, 0).prepare(&s);
    let passes = prepared
        .render_lighting(&camera(), &mut frame, None)
        .unwrap();
    assert_eq!(frame.linear().unwrap()[0], vec3(0.5, 0., 0.75));
    assert_eq!(passes.pixels()[0][LightPass::Emission], Vec3::X * 0.5);
    assert_eq!(passes.pixels()[0][LightPass::Environment], Vec3::Z * 0.75);
    let passes = prepared
        .with_transparent_background()
        .render_lighting(&camera(), &mut frame, None)
        .unwrap();
    assert_eq!(frame.ids(), &[id]);
    assert_eq!(frame.rgba()[3], 64);
    assert_eq!(frame.linear().unwrap()[0], Vec3::X * 2.);
    assert_eq!(passes.pixels()[0][LightPass::Environment], Vec3::ZERO);
    assert_eq!(passes.pixels()[0].beauty(), frame.linear().unwrap()[0]);
}

#[test]
fn coincident_layers_do_not_double_count_shared_edges_or_consume_bounces() {
    let mut s = scene();
    let a = s.push(lamp(0., Vec3::X, 0.25));
    let b = s.push(lamp(0., Vec3::Y, 0.5));
    let c = s.push(lamp(-0.5, Vec3::Z, 1.));
    let cam = camera();
    let data = Passes::render([1, 1], View::new(&s, &cam), None, None, &[], 1).unwrap();
    assert_eq!(data.surfaces()[0].part, a);
    assert_eq!(
        &data.coverage()[0].0[..3],
        &[(b, 0.375), (c, 0.375), (a, 0.25)]
    );
    let actual = pixel(&s, 1024, 0);
    assert!(
        actual.abs_diff_eq(vec3(0.25, 0.375, 0.375), 0.015),
        "{actual:?}"
    );
}

#[test]
fn cryptomatte_combines_analytic_coverage_and_shutter_weights() {
    let mut a = scene();
    let front = a.push(plane(1., blend(0.25)));
    let back = a.push(plane(0., blend(0.5)));
    let mut b = a.clone();
    b.instances[0].material.opacity = 0.75;
    let cam = camera();
    let v = View::new(&a, &cam);
    let exposure = [(v, 1.0), (View::new(&b, &cam), 3.0)];
    let passes = Passes::render([1, 1], v, None, None, &exposure, 1).unwrap();
    assert_eq!(
        &passes.coverage()[0].0[..2],
        &[(front, 0.625), (back, 0.1875)]
    );
}

#[test]
fn a_disappearing_layer_invalidates_its_motion_correspondence() {
    let mut a = scene();
    a.push(plane(1., blend(0.25)));
    let mut b = a.clone();
    b.instances[0].material.opacity = 0.;
    let cam = camera();
    let center = View::new(&a, &cam);
    let next = View::new(&b, &cam);
    let passes = Passes::render([1, 1], center, Some(center), Some(next), &[], 1).unwrap();
    assert_eq!(passes.surfaces()[0].valid, [true, false]);
}

#[test]
fn cached_opacity_edits_refresh_without_rebuilding_mesh_trees() {
    let mut s = scene();
    let first = s.push(lamp(1., Vec3::X, 1.));
    let second = s.push(lamp(0., Vec3::Y, 1.));
    let mut bvh = Bvh::default();
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    let tracer = tracer(1, 0);
    for (mode, opacity, id) in [
        (AlphaMode::Opaque, 0., first),
        (AlphaMode::Blend, 0., second),
        (AlphaMode::Mask { cutoff: 0.4 }, 0.4, first),
        (AlphaMode::Mask { cutoff: 0.5 }, 0.4, second),
    ] {
        s.instances[0].material.alpha_mode = mode;
        s.instances[0].material.opacity = opacity;
        tracer
            .prepare_cached(&s, &mut bvh)
            .render(&camera(), &mut frame);
        assert_eq!(frame.ids(), &[id]);
    }
    assert!(bvh.stats().refit);
    assert_eq!(bvh.stats().built_meshes, 0);
}

#[test]
fn shadows_multiply_layer_transmittance_and_emission_coverage_once() {
    let mut s = scene();
    s.push(plane(0., Material::default()));
    s.lighting
        .lights
        .push(DirectionalLight::new(Vec3::Z, Vec3::ONE));
    let unoccluded = pixel(&s, 1, 0);
    s.push(plane(4., blend(0.25)));
    s.push(plane(5., blend(0.5)));
    assert!(pixel(&s, 1, 0).abs_diff_eq(0.375 * unoccluded, 1e-6));

    let mut m = scene();
    m.push(plane(0., Material::default()));
    m.push(lamp(5., Vec3::ONE, 1.0));
    let full = pixel(&m, 1024, 0);
    m.instances[1].material.opacity = 0.5;
    m.push(plane(4., blend(0.5)));
    let direct = pixel(&m, 1024, 0);
    let combined = pixel(&m, 1024, 1);
    assert!(
        direct.abs_diff_eq(0.25 * full, 1e-5),
        "{direct:?} vs {full:?}"
    );
    assert!(
        (combined / direct).abs_diff_eq(Vec3::ONE, 0.04),
        "{combined:?} vs {direct:?}"
    );
}

#[test]
fn textured_emitter_mask_and_blend_match_half_panel_energy() {
    // A symmetric panel illuminates a point on its axis. The texture
    // removes the left half and gives the right half alpha 128/255.
    let mut s = scene();
    s.push(plane(0., Material::default()));
    s.push(lamp(4., Vec3::ONE, 1.0));
    let full = pixel(&s, 4096, 0);
    s.instances[1].textures = Some(alpha_map().into());
    for (mode, expected) in [
        (AlphaMode::Mask { cutoff: 0.5 }, 0.5),
        (AlphaMode::Blend, 0.5 * 128.0 / 255.0),
    ] {
        s.instances[1].material.alpha_mode = mode;
        for bounces in 0..=1 {
            let energy = pixel(&s, 4096, bounces) / full;
            assert!(
                energy.abs_diff_eq(Vec3::splat(expected), 0.015),
                "{mode:?} {energy:?}"
            );
        }
    }
}

#[test]
fn transmitted_path_visits_blended_and_masked_geometry_without_extra_bounces() {
    let mut s = scene();
    let clear = Material {
        transmission: 1.0,
        base_ior: 1.,
        roughness: 0.,
        ..Default::default()
    };
    s.push(plane(1., clear));
    s.push(plane(
        0.5,
        Material {
            alpha_mode: AlphaMode::Mask { cutoff: 0.5 },
            ..blend(0.)
        },
    ));
    s.push(lamp(0., Vec3::X, 0.25));
    s.push(lamp(-1., Vec3::Y, 1.0));
    let mut frame = Frame::new(1, 1).unwrap();
    let lights = tracer(1024, 1)
        .prepare(&s)
        .render_lighting(&camera(), &mut frame, None)
        .unwrap();
    assert!(
        lights.pixels()[0][LightPass::TransmissionDirect].abs_diff_eq(vec3(0.25, 0.75, 0.), 0.002)
    );
}

#[test]
fn transparent_film_keeps_partial_edge_samples_and_batch_reproducibility() {
    let mut s = scene();
    s.push(lamp(0., Vec3::X, 0.45).with_textures(alpha_map()));
    s.push(lamp(-1., Vec3::Y, 0.3));
    let mut cam = camera();
    cam.projection = Projection::Orthographic { height: 2.1 };
    let render = |workers| {
        ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
            .install(|| {
                let prepared = tracer(64, 0).prepare(&s).with_transparent_background();
                let mut image = Frame::new(11, 9).unwrap();
                image.enable_linear();
                let mut split = image.clone();
                prepared.render(&cam, &mut image);
                let mut progressive = prepared.progressive(&cam, &split);
                progressive.advance(&mut split, 3);
                progressive.advance(&mut split, 21);
                progressive.advance(&mut split, 40);
                assert_eq!(image.rgba(), split.rgba());
                assert_eq!(image.linear(), split.linear());
                assert!(
                    image
                        .rgba()
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| p[3] > 0 && p[3] < 75)
                );
                image
            })
    };
    let a = render(1);
    let b = render(3);
    assert_eq!(a.linear(), b.linear());
    assert_eq!(a.rgba(), b.rgba());
}

#[test]
fn adaptive_stopping_tracks_edges_even_when_rgb_is_black() {
    let mut s = scene();
    s.lighting.background = Vec3::ZERO;
    s.push(lamp(0., Vec3::ZERO, 0.5).with_transform(Mat4::from_translation(-Vec3::X)));
    let prepared = tracer(64, 0).prepare(&s);
    let options = AdaptiveSampling {
        min_samples: 8,
        relative_error: 0.,
        absolute_error: 0.,
    };
    let mut frame = Frame::new(1, 1).unwrap();
    assert_eq!(prepared.render_adaptive(&camera(), &mut frame, options), 8);
    let paths =
        prepared
            .with_transparent_background()
            .render_adaptive(&camera(), &mut frame, options);
    assert_eq!(paths, 64);
    assert_eq!(frame.rgba(), &[0, 0, 0, 64]);
}

#[test]
fn cutouts_and_partial_blockers_control_forward_caustic_transport() {
    let mut s = scene();
    s.lighting
        .lights
        .push(DirectionalLight::new(Vec3::Z, Vec3::ONE));
    s.push(plane(0., Material::default()));
    let glass = Material {
        transmission: 1.0,
        base_ior: 1.,
        roughness: 0.,
        ..Default::default()
    };
    s.push(
        Instance::new(geometry::cuboid(vec3(1., 1., 0.4)).unwrap(), glass)
            .with_transform(Mat4::from_translation(Vec3::Z)),
    );
    s.push(plane(2., blend(1.0)));
    let count = |scene: &Scene| {
        tracer(1, 0)
            .prepare(scene)
            .with_caustics(Caustics {
                photons: 4096,
                radius: 0.1,
                ..Default::default()
            })
            .caustic_photons()
    };
    assert_eq!(count(&s), 0);
    s.instances[2].material.opacity = 0.5;
    let partial = count(&s);
    assert!((1860..2240).contains(&partial), "{partial}");
    s.instances[2].material.alpha_mode = AlphaMode::Mask { cutoff: 0.6 };
    assert_eq!(count(&s), 4096);
}

#[test]
fn fully_cut_out_emitter_preserves_opaque_render_bit_for_bit() {
    let mut s = scene();
    s.lighting.ambient = Vec3::splat(0.2);
    s.push(plane(0., Material::default()));
    s.lighting
        .lights
        .push(DirectionalLight::new(Vec3::Z, Vec3::ONE));
    let reference = pixel(&s, 64, 3);
    let mut hole = lamp(1., Vec3::splat(50.), 0.);
    hole.material.alpha_mode = AlphaMode::Mask { cutoff: 0.5 };
    s.push(hole);
    assert_eq!(pixel(&s, 64, 3), reference);
}

use super::*;
use crate::{Instance, Mesh, texture::Wrap};

#[test]
fn packed_channels_round_trip_through_instance_surface() {
    let graph = MaterialGraph {
        base_color: Some(Vec3::new(0.18, 0.7, 0.0).into()),
        roughness: Some(0.25.into()),
        metallic: Some(0.75.into()),
        emission: Some(Vec3::new(0.3, 0.0, 0.8).into()),
        transmission: Some(0.4.into()),
        normal: Some(Bump {
            height: Signal::u(),
            strength: 1.0,
        }),
    };
    let maps = graph.bake(7, 3).unwrap();
    let mesh = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]])
        .unwrap()
        .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::Y])
        .unwrap();
    let part = Instance::new(mesh, graph.neutral_factors()).with_textures(maps);
    let (m, n) = part.surface(0, Vec3::new(0.0, 0.5, 0.5), Vec3::Z);
    assert!(m.albedo.abs_diff_eq(Vec3::new(0.18, 0.7, 0.0), 0.004));
    assert!(m.emission.abs_diff_eq(Vec3::new(0.3, 0.0, 0.8), 0.004));
    assert!((m.roughness - 0.25).abs() < 0.002);
    assert!((m.metallic - 0.75).abs() < 0.002);
    assert!((m.transmission - 0.4).abs() < 0.002);
    assert!(n.abs_diff_eq((Vec3::Z - Vec3::X).normalize(), 0.01));
}

#[test]
fn periodic_fields_wrap_in_both_directions() {
    let p = Vec2::new(0.125, 0.875);
    for q in [p + Vec2::X, p - Vec2::Y, p + Vec2::ONE] {
        let noise = |x| pattern::noise(x, [6, 4], 5, 456);
        assert_eq!(noise(p), noise(q));
        for mode in [Voronoi::Cell, Voronoi::Distance, Voronoi::Edge] {
            let cell = |x| pattern::voronoi(x, [5, 7], u32::MAX, mode);
            assert_eq!(cell(p), cell(q));
        }
    }
}

#[test]
fn subpixel_samples_average_in_linear_light_and_keep_unused_factors() {
    let bands = Signal::wave(Vec2::X, 0.0);
    let graph = MaterialGraph {
        base_color: Some(bands.clone()),
        roughness: Some(bands),
        ..Default::default()
    };
    let maps = graph
        .bake_with(BakeOptions {
            width: 1,
            height: 1,
            samples_per_axis: 4,
            wrap: Wrap::Clamp,
        })
        .unwrap();
    let color = maps.base_color.unwrap();
    assert_eq!(color.wrap_u, Wrap::Clamp);
    assert_eq!(color.texture.rgba(), [188, 188, 188, 255]);
    let channels = maps.metallic_roughness.unwrap();
    assert_eq!(channels.texture.rgba()[2], 255);
    assert_eq!(
        graph.neutral_factors().metallic,
        Material::default().metallic
    );
    assert!(maps.transmission.is_none() && maps.normal.is_none() && maps.emission.is_none());
}

#[test]
fn repeated_bakes_and_parallel_schedules_match() {
    let make = |seed| {
        let field = Signal::noise([8, 12], 4, seed);
        let rings = Signal::rings(Vec2::splat(0.5), 10., &field);
        let mask = Signal::voronoi([6, 4], 17, Voronoi::Edge).smoothstep(0.02, 0.4);
        let graph = MaterialGraph {
            base_color: Some(mask.mix(
                rings,
                field.ramp([(0., Vec3::X), (0.5, Vec3::Y), (1., Vec3::Z)]),
            )),
            ..Default::default()
        };
        graph.bake(83, 47).unwrap().base_color.unwrap().texture
    };
    let one = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let first = one.install(|| make(4));
    assert_eq!(first.rgba(), make(4).rgba());
    assert_ne!(first.rgba(), make(5).rgba());
}

#[test]
fn malformed_inputs_are_errors() {
    let bake = |s| {
        MaterialGraph {
            roughness: Some(s),
            ..Default::default()
        }
        .bake(5, 7)
    };
    for invalid in [
        Signal::noise([0, 3], 1, 7),
        Signal::noise([1, 3], 13, 0),
        Signal::u().ramp([(0.5, Vec3::X), (0.5, Vec3::Y)]),
        Signal::v().smoothstep(1., 0.),
        Signal::from(f32::NAN),
    ] {
        assert!(matches!(bake(invalid), Err(GraphError::Parameter(_))));
    }
    assert!(matches!(
        bake(Signal::from(f32::MAX) * 2.0),
        Err(GraphError::NonFinite(_))
    ));
    assert!(matches!(
        MaterialGraph::default().bake(u32::MAX, 1),
        Err(GraphError::Dimensions)
    ));
}

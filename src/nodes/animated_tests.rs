use super::*;
use crate::{
    animation::{Channel, Keyframe},
    texture::{Texture, TextureMap, Wrap},
};
use glam::{vec2, vec3};
use std::time::Duration;

fn opts() -> BakeOptions {
    BakeOptions {
        width: 23,
        height: 17,
        samples_per_axis: 2,
        wrap: Wrap::Repeat,
    }
}
fn emission(c: impl Into<Signal>) -> MaterialGraph {
    MaterialGraph {
        emission: Some(c.into()),
        ..Default::default()
    }
}
fn sample(g: &MaterialGraph, uv: Vec2) -> Vec3 {
    g.compile()
        .unwrap()
        .at(Duration::ZERO)
        .unwrap()
        .sample_linear(Output::Emission, uv)
        .unwrap()
}

#[test]
fn time_parameters_and_keyframe_drivers_are_seekable() {
    let s = Duration::from_secs;
    let brightness = Scalar::driven(
        Channel::new([Keyframe::new(s(0), 0.25), Keyframe::new(s(2), 1.25)]).unwrap(),
    );
    let tint = Color::parameter("tint", Vec3::X);
    let uv = Uv::mesh();
    let graph = emission(tint.scale(brightness * uv.u() + Scalar::seconds() * 0.5));
    let program = graph.compile().unwrap();
    let read = |inputs: &Inputs| {
        program
            .bind(inputs)
            .unwrap()
            .sample_linear(Output::Emission, Vec2::ONE)
            .unwrap()
    };
    let mut inputs = Inputs::at(s(1));
    assert_eq!(read(&inputs), Vec3::X * 1.25);
    inputs.set_color("tint", Vec3::Z);
    assert_eq!(read(&inputs), Vec3::Z * 1.25);
    inputs.time = Duration::ZERO;
    assert_eq!(read(&inputs), Vec3::Z * 0.25);
    inputs.time = s(1);
    assert_eq!(read(&inputs), Vec3::Z * 1.25);
    inputs.set_scalar("tint", 0.2);
    assert!(matches!(
        program.bind(&inputs),
        Err(GraphError::Parameter(_))
    ));
}

#[test]
fn exact_period_survives_long_timestamps_and_out_of_order_bakes() {
    let period = Duration::from_millis(1700);
    let phase = Scalar::phase(period) * std::f32::consts::TAU;
    let uv = (Uv::mesh() - Vec2::splat(0.5)).rotate(phase);
    let g = emission(uv.noise([4, 7], 3, 17));
    let graph = g.compile().unwrap();
    let bake = |time| {
        graph
            .at(time)
            .unwrap()
            .bake(opts())
            .unwrap()
            .emission
            .unwrap()
            .texture
    };
    let time = Duration::from_secs(13_000_000_000);
    let start = bake(time);
    assert_ne!(start.rgba(), bake(time + period / 5).rgba());
    assert_eq!(start.rgba(), bake(time + period).rgba());
    assert_eq!(start.rgba(), bake(time).rgba());
}

#[test]
fn color_drivers_and_node_math_preserve_channel_types() {
    let track = Channel::new([Keyframe::new(Duration::ZERO, vec3(1., 2., 4.))]).unwrap();
    let c = Color::driven(track);
    let uv = Uv::combine(c.red(), c.green());
    let out = Color::rgb(
        uv.u().remap([1., 0.], [5., 2.]),
        uv.v().power(2.),
        c.blue().divide(0.),
    );
    assert_eq!(sample(&emission(out), Vec2::ZERO), vec3(5., 4., 0.));
    let v = Scalar::from(-0.75).fract();
    assert_eq!(sample(&emission(v), Vec2::ZERO), Vec3::splat(0.25));
}

#[test]
fn float_images_round_trip_hdr_and_signed_values() {
    let uv = Uv::mesh();
    let c = Color::rgb(uv.u() + 8., uv.v() - 3., 0.00012345);
    let g = emission(c);
    let shader = g.compile().unwrap().at(Duration::ZERO).unwrap();
    let options = BakeOptions {
        width: 8,
        height: 4,
        ..opts()
    };
    let image = shader.bake_linear(Output::Emission, options).unwrap();
    assert_eq!(image.pixels().len(), 32);
    let p = vec2(0.0625, 0.125);
    let expected = vec3(8.0625, -2.875, 0.00012345);
    assert_eq!(image.sample(p), expected);
    assert_eq!(image.sample(p - Vec2::ONE), expected);
    assert_eq!(sample(&emission(uv.float_image(image)), p), expected);
    assert_eq!(
        shader
            .bake(options)
            .unwrap()
            .emission
            .unwrap()
            .texture
            .rgba()[..4],
        [255, 0, 0, 255]
    );
    assert!(shader.bake_linear(Output::Metallic, options).is_err());
}

#[test]
fn image_data_and_color_follow_sampler_settings() {
    let mut map =
        TextureMap::new(Texture::from_rgba8(2, 1, vec![128, 0, 0, 255, 0, 128, 0, 255]).unwrap());
    map.wrap_u = Wrap::Clamp;
    let uv = Uv::mesh() + vec2(0.5, 0.);
    let data = sample(&emission(uv.data(map.clone())), Vec2::ONE);
    let color = sample(&emission(uv.image(map)), Vec2::ONE);
    assert_eq!(data, Vec3::Y * (128. / 255.));
    assert!(color.abs_diff_eq(Vec3::Y * 0.21586, 1e-5));
}

#[test]
fn mapped_fields_repeat_and_weaves_distinguish_warp_from_weft() {
    let uv = Uv::mesh();
    let p = vec2(1. / 40., 1. / 40.);
    for weave in [Weave::Plain, Weave::Basket, Weave::Twill, Weave::Satin] {
        let cloth = uv.weave([20, 20], weave, 0.86);
        let graph = emission(Color::rgb(cloth.warp, cloth.height, cloth.occlusion));
        let v = sample(&graph, p);
        assert!(v.abs_diff_eq(sample(&graph, p + Vec2::ONE), 1e-5));
        assert!(v.y > 0.6 && v.z > 0.75);
    }
    let plain = uv.weave([20, 20], Weave::Plain, 0.86);
    let g = emission(plain.warp);
    assert_eq!(sample(&g, p), Vec3::ONE);
    assert_eq!(sample(&g, p + vec2(0.05, 0.)), Vec3::ZERO);
    let g = emission(uv.brick([4, 4], 0.1));
    assert_eq!(sample(&g, vec2(0., 0.125)), Vec3::ZERO);
    assert_eq!(sample(&g, vec2(0., 0.375)), Vec3::ONE);
    for s in [
        uv.noise([2, 4], 2, 1),
        uv.voronoi([3, 5], 4, Voronoi::Edge),
        uv.checker([8, 8]),
    ] {
        let g = emission(s);
        let p = vec2(-0.125, 0.625);
        assert_eq!(sample(&g, p), sample(&g, p + Vec2::ONE));
    }
}

#[test]
fn rejects_invalid_driver_and_mapping_parameters() {
    for signal in [
        Scalar::phase(Duration::ZERO),
        Scalar::parameter("", 0.5),
        Scalar::from(1.).remap([2., 2.], [0., 1.]),
        Uv::mesh().weave([1, 2], Weave::Plain, 0.).height,
        Uv::mesh().checker([0, 1]),
    ] {
        assert!(emission(signal).compile().is_err());
    }
    let mut inputs = Inputs::default();
    inputs.set_scalar("hot", f32::NAN);
    let g = emission(Scalar::parameter("hot", 0.2));
    assert!(matches!(
        g.compile().unwrap().bind(&inputs),
        Err(GraphError::NonFinite(_))
    ));
}

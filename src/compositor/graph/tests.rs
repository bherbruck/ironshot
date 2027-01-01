use super::*;
use crate::{
    Lighting,
    animation::Keyframe,
    compositor::{Layer, PathBuilder},
};
use glam::{Vec4, vec2, vec3, vec4};
use std::time::Duration;

fn plate(w: u32, h: u32) -> Frame {
    let mut f = Frame::new(w, h).unwrap();
    f.enable_linear();
    f
}

fn run(image: Image, w: u32, h: u32) -> LinearImage {
    image
        .compile()
        .unwrap()
        .render(&plate(w, h), &[], Duration::ZERO)
        .unwrap()
}

fn still(pixels: Vec<Vec4>) -> Image {
    Image::still(LinearImage::new(pixels.len() as u32, 1, pixels).unwrap())
}

#[test]
fn shared_nodes_evaluate_once_and_outputs_keep_straight_hdr() {
    let red = Image::solid(Vec3::X * 4., 0.5);
    let blue = Image::solid(Vec3::Z * 2., 0.5);
    let pair = red.over(&blue);
    let graph = pair.mix(&pair, &pair.alpha()).compile().unwrap();
    assert_eq!(graph.node_count(), 5);
    let p = graph
        .render(&plate(1, 1), &[], Duration::ZERO)
        .unwrap()
        .pixels()[0];
    assert!(p.abs_diff_eq(vec4(8. / 3., 0., 2. / 3., 0.75), 1e-6));
    fn thread_safe<T: Send + Sync>() {}
    thread_safe::<Composite>();
    thread_safe::<CompositeError>();
}

#[test]
fn shared_coverage_and_morphology_work_on_both_axes() {
    let mut f = plate(7, 5);
    let index = 2 * 7 + 3;
    f.ids[index] = 7;
    f.faces[index] = 12;
    f.depth[index] = 0.8;
    let m = Mask::face(7, 12).intersect(&Mask::depth(0.1, 0.7));
    let dilated = m.expand(1);
    let center = dilated.expand(-1);
    let outline = dilated.subtract(&center);
    let graph = outline.grayscale().compile().unwrap();
    let out = graph.render(&f, &[], Duration::ZERO).unwrap();
    assert_eq!(out.pixels().iter().filter(|p| p.x == 1.).count(), 8);
    assert_eq!(out.pixels()[index], Vec4::W);
    graph
        .apply(&mut f, &Lighting::default(), Duration::ZERO)
        .unwrap();
    assert_eq!(f.ids()[index], 7);
    assert_eq!(f.faces()[index], 12);
    assert_eq!(f.depth()[index], 0.8);
}

#[test]
fn bilateral_color_support_uses_porter_duff_alpha() {
    let fg = Image::solid(vec3(0.8, 0.2, 0.), 0.5);
    let bg = Image::solid(vec3(0.3, 0.6, 0.), 0.5);
    let mixed = run(fg.blend(&bg, Blend::Multiply), 1, 1);
    let rgb = (vec3(0.8, 0.2, 0.) + vec3(0.3, 0.6, 0.) + vec3(0.24, 0.12, 0.)) / 3.;
    assert!(mixed.pixels()[0].abs_diff_eq(rgb.extend(0.75), 1e-6));
    let clear = Image::solid(Vec3::ONE, 0.);
    assert_eq!(
        run(fg.blend(&clear, Blend::Multiply), 1, 1).pixels()[0],
        vec4(0.8, 0.2, 0., 0.5)
    );
}

#[test]
fn filters_do_not_bleed_hidden_color_or_dim_constant_fields() {
    let edge = still(vec![
        vec4(4., 0., 0., 1.),
        vec4(0., 30., 0., 0.),
        Vec4::ZERO,
    ]);
    for node in [edge.blur(0.9), edge.directional_blur(vec2(3., 0.), 16)] {
        let result = run(node, 3, 1);
        let p = result.pixels()[1];
        assert!(p.w > 0. && p.w < 1.);
        assert!(p.truncate().abs_diff_eq(Vec3::X * 4., 1e-5));
    }
    for sigma in [0., 0.25, 3.7, 7., 64., 512.] {
        let flat = run(Image::solid(Vec3::splat(3.), 0.4).blur(sigma), 5, 7);
        assert!(
            flat.pixels()
                .iter()
                .all(|p| p.abs_diff_eq(vec4(3., 3., 3., 0.4), 1e-5))
        );
    }
}

#[test]
fn chroma_distance_ignores_brightness_and_spill_preserves_luma() {
    let subject = vec4(0.18, 0.34, 0.17, 0.6);
    let input = still(vec![
        Vec3::Y.extend(1.),
        vec4(0., 0.03, 0., 0.2),
        subject,
        Vec4::W,
    ]);
    let keyed = run(input.key(Keyer::default()), 4, 1);
    assert_eq!(keyed.pixels()[0], Vec4::ZERO);
    assert_eq!(keyed.pixels()[1], Vec4::ZERO);
    assert_eq!(keyed.pixels()[3], Vec4::W);
    let corrected = keyed.pixels()[2];
    let luma = vec4(0.2126, 0.7152, 0.0722, 0.);
    assert!(corrected.y < subject.y);
    assert!((corrected.dot(luma) - subject.dot(luma)).abs() < 1e-6);
    assert_eq!(corrected.w, subject.w);
}

#[test]
fn transform_and_fade_are_seekable_and_sample_premultiplied_color() {
    let keys = Channel::new([
        Keyframe::new(Duration::ZERO, Vec2::ZERO),
        Keyframe::new(Duration::from_secs(2), Vec2::X),
    ])
    .unwrap();
    let placement = Placement {
        translation: Some(keys),
        ..Default::default()
    };
    let source = still(vec![vec4(2., 0., 0., 1.), vec4(0., 0., 8., 0.)]);
    let fade = Channel::new([
        Keyframe::new(Duration::ZERO, 1.),
        Keyframe::new(Duration::from_secs(2), 0.),
    ])
    .unwrap();
    let graph = source.transform(placement).fade(fade).compile().unwrap();
    let read = |s| {
        graph
            .render(&plate(2, 1), &[], Duration::from_secs(s))
            .unwrap()
    };
    let half = read(1);
    assert_eq!(half.pixels(), [vec4(2., 0., 0., 0.25); 2]);
    assert_eq!(read(2).pixels(), [Vec4::ZERO; 2]);
    assert_eq!(read(1).pixels(), half.pixels());
}

#[test]
fn vector_layer_glow_and_grade_survive_transparent_film() {
    let layer = Layer::new(
        PathBuilder::from_circle(7.5, 7.5, 2.5).unwrap(),
        Vec3::X * 3.,
    );
    let src = Image::layers([layer]);
    let settings = Glow {
        sigma: 2.,
        ..Default::default()
    };
    let out = run(
        src.grade(Grade {
            stops: 1.,
            ..Default::default()
        })
        .glow(settings),
        15,
        15,
    );
    let center = out.pixels()[7 * 15 + 7];
    let outside = out.pixels()[7 * 15 + 11];
    assert!(center.x > 6. && center.w == 1.);
    assert!(outside.w > 0. && outside.w < 1. && outside.x > 0.);
    assert_eq!(outside.y, 0.);
    let primary = run(
        Image::solid(Vec3::X, 0.3).grade(Grade {
            saturation: 0.,
            ..Default::default()
        }),
        1,
        1,
    );
    assert!(primary.pixels()[0].abs_diff_eq(Vec3::splat(0.2126).extend(0.3), 1e-5));
}

#[test]
fn auxiliary_plates_are_runtime_inputs_and_failures_are_transactional() {
    let graph = Image::plate(0).over(&Image::input()).compile().unwrap();
    let mut dst = plate(2, 1);
    let mut src = plate(2, 1);
    src.linear[0] = Vec3::Y;
    src.rgba[3] = 255;
    let light = Lighting::default();
    assert!(matches!(
        graph.apply(&mut dst, &light, Duration::ZERO),
        Err(CompositeError::MissingPlate(0))
    ));
    assert!(matches!(
        graph.apply_with(&mut dst, &[&plate(1, 1)], &light, Duration::ZERO),
        Err(CompositeError::Size)
    ));
    assert_eq!(dst.linear, [Vec3::ZERO; 2]);
    graph
        .apply_with(&mut dst, &[&src], &light, Duration::ZERO)
        .unwrap();
    assert_eq!(dst.linear, [Vec3::Y, Vec3::ZERO]);
    let invalid = Image::solid(Vec3::splat(f32::MAX), 1.)
        .grade(Grade {
            stops: 16.,
            ..Default::default()
        })
        .compile()
        .unwrap();
    assert!(invalid.apply(&mut dst, &light, Duration::ZERO).is_err());
    assert_eq!(dst.linear, [Vec3::Y, Vec3::ZERO]);
}

#[test]
fn malformed_inputs_are_rejected() {
    assert!(Image::input().blur(f32::NAN).compile().is_err());
    assert!(
        Image::input()
            .grade(Grade {
                gamma: Vec3::ZERO,
                ..Default::default()
            })
            .compile()
            .is_err()
    );
    assert!(
        Image::input()
            .key(Keyer {
                color: Vec3::ZERO,
                ..Default::default()
            })
            .compile()
            .is_err()
    );
    let deep = (0..257).fold(Image::input(), |p, _| p.blur(0.));
    assert!(matches!(deep.compile(), Err(CompositeError::Depth)));
}

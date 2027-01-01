use super::*;
use crate::{ToneMap, animation::Keyframe};
use glam::vec3;

fn rect(w: f32, h: f32) -> Path {
    PathBuilder::from_rect(Rect::from_xywh(0., 0., w, h).unwrap())
}

fn draw(layers: &[Layer], ms: u64) -> Frame {
    let mut frame = Frame::new(8, 4).unwrap();
    frame.enable_linear();
    let lighting = Lighting {
        tone_map: ToneMap::Clip,
        ..Default::default()
    };
    composite(&mut frame, &lighting, layers, Duration::from_millis(ms)).unwrap();
    frame
}

#[test]
fn linear_hdr_over_transparent_film() {
    let mut a = Layer::new(rect(4., 4.), Vec3::X * 4.);
    let mut b = Layer::new(rect(2., 2.), Vec3::Y * 2.);
    a.opacity = 0.5;
    b.opacity = 0.5;
    let frame = draw(&[a, b], 0);
    assert!(frame.linear[0].abs_diff_eq(vec3(4. / 3., 4. / 3., 0.), 0.005));
    assert_eq!(frame.rgba[3], 192);
    assert_eq!(frame.linear[2], Vec3::X * 4.);
    assert_eq!(frame.rgba[11], 128);
    assert_eq!(&frame.rgba[28..32], &[0; 4]);
}

#[test]
fn seek_moving_matte_with_local_transform() {
    let mut matte = Matte::new(rect(2., 2.));
    matte.inverted = true;
    matte.placement.translation = Some(
        Channel::new([
            Keyframe::new(Duration::ZERO, Vec2::ZERO),
            Keyframe::new(Duration::from_secs(1), vec2(4., 0.)),
        ])
        .unwrap(),
    );
    let mut layer = Layer::new(rect(6., 2.), Vec3::ONE);
    layer.placement.base = Affine2::from_translation(vec2(1., 1.));
    layer.matte = Some(matte);
    let layers = [layer];
    let middle = draw(&layers, 500);
    assert_eq!(
        &middle.linear[8..16],
        &[
            Vec3::ZERO,
            Vec3::ONE,
            Vec3::ONE,
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::ONE,
            Vec3::ONE,
            Vec3::ZERO
        ]
    );
    assert_ne!(middle.rgba(), draw(&layers, 0).rgba());
    assert_eq!(middle.rgba(), draw(&layers, 500).rgba());
}

#[test]
fn open_stroke_clips_and_fades() {
    let mut path = PathBuilder::new();
    path.move_to(-4., 1.);
    path.line_to(4., 1.);
    let mut line = Layer::stroke(
        &path.finish().unwrap(),
        &Stroke {
            width: 2.,
            ..Default::default()
        },
        Vec3::ONE,
    )
    .unwrap();
    line.fade = Some(
        Channel::new([
            Keyframe::new(Duration::ZERO, 0.),
            Keyframe::new(Duration::from_secs(1), 1.),
        ])
        .unwrap(),
    );
    let frame = draw(&[line], 500);
    assert_eq!(frame.rgba[3], 128);
    assert_eq!(frame.rgba[3 + 4 * 4], 0);
    assert_eq!(frame.rgba[3 + 4 * 16], 0);
}

#[test]
fn rejects_invalid_fonts_and_missing_linear_plane() {
    let mut frame = Frame::new(8, 4).unwrap();
    assert!(matches!(
        composite(&mut frame, &Lighting::default(), &[], Duration::ZERO),
        Err(GraphicsError::MissingLinear)
    ));
    assert!(matches!(
        Title::new(&[], "test", 8, 4),
        Err(GraphicsError::Font(_))
    ));
}

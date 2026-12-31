use super::*;
use std::time::Duration;

const MS: fn(u64) -> Duration = Duration::from_millis;

#[test]
fn last_edit_wins_with_right_hand_derivative() {
    let channel = Channel::new([
        Keyframe::new(MS(250), 8.0_f32).with_ease(Ease::AutoBezier),
        Keyframe::new(MS(750), -3.0),
        Keyframe::new(MS(100), 1.0).with_ease(Ease::Hold),
        Keyframe::new(MS(250), 7.0),
    ])
    .unwrap();
    assert_eq!(channel.sample(Duration::ZERO), 1.0);
    assert_eq!(channel.sample(MS(250) - Duration::from_nanos(1)), 1.0);
    assert_eq!(channel.sample(MS(250)), 7.0);
    assert_eq!(channel.velocity(MS(250)), -20.0);
    assert_eq!(channel.sample(MS(500)), 2.0);
    assert_eq!(channel.velocity(MS(750)), 0.0);
    assert_eq!(channel.sample(Duration::MAX), -3.0);
}

#[test]
fn asymmetric_bezier_and_same_value_excursion() {
    let channel = Channel::new([
        Keyframe::new(MS(0), 10.0_f32).with_ease(Ease::continuous_bezier(40., 90., 25.)),
        Keyframe::new(MS(1000), 30.).with_ease(Ease::continuous_bezier(-16., 50., 5.)),
    ])
    .unwrap();
    let time = Duration::from_nanos(406_250_000);
    assert!((channel.sample(time) - 26.75).abs() < 1e-5);
    assert!((channel.velocity(time) - 30.4).abs() < 1e-4);
    assert!(channel.sample(MS(900)) > 30.);
    let bump = Channel::new([
        Keyframe::new(MS(0), 3.0_f32).with_ease(Ease::continuous_bezier(8., 0.1, 50.)),
        Keyframe::new(MS(1000), 3.).with_ease(Ease::continuous_bezier(-8., 50., 0.1)),
    ])
    .unwrap();
    assert_eq!(bump.sample(MS(500)), 6.);
    assert_eq!(bump.velocity(MS(500)), 0.);
}

#[test]
fn auto_speed_stops_at_extrema() {
    let channel = Channel::new([
        Keyframe::new(MS(0), 0.0_f32),
        Keyframe::new(MS(1000), 2.).with_ease(Ease::AutoBezier),
        Keyframe::new(MS(3000), 10.).with_ease(Ease::AutoBezier),
        Keyframe::new(MS(4000), 8.),
    ])
    .unwrap();
    assert!((channel.velocity(MS(1000)) - 18. / 7.).abs() < 1e-5);
    assert_eq!(channel.velocity(MS(3000)), 0.);
    for i in 0..=400 {
        assert!(channel.sample(MS(i * 10)) <= 10.);
    }
}

#[test]
fn transform_moves_in_a_short_arc() {
    let end = Transform {
        rotation: -Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        translation: Vec3::X * 2.0,
        scale: Vec3::splat(3.0),
    };
    let channel = Channel::new([
        Keyframe::new(MS(0), Transform::IDENTITY).with_ease(Ease::Smooth),
        Keyframe::new(MS(1000), end).with_ease(Ease::Smooth),
    ])
    .unwrap();
    let center = channel.sample(MS(500));
    assert!(center.rotation.is_normalized());
    assert!((center.rotation * Vec3::X).abs_diff_eq((Vec3::X - Vec3::Z).normalize(), 1e-6));
    assert_eq!(center.translation, Vec3::X);
    assert_eq!(center.scale, Vec3::splat(2.));
    assert_eq!(channel.sample_looped(MS(1000), LoopMode::Cycle), end);
    assert_eq!(
        channel.sample_looped(MS(1250), LoopMode::PingPong),
        channel.sample(MS(750))
    );
    assert_eq!(
        channel.sample_looped(MS(1250), LoopMode::Cycle),
        channel.sample(MS(250))
    );
}

#[test]
fn invalid_input() {
    assert!(Channel::<f32>::new([]).is_err());
    assert!(Channel::new([Keyframe::new(MS(0), f32::NAN)]).is_err());
    assert!(Channel::new([Keyframe::new(MS(0), Quat::from_xyzw(0., 0., 0., 0.))]).is_err());
}

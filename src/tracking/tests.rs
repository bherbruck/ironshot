use super::*;
use crate::{Lighting, ToneMap};
use glam::{Vec3, vec2};

fn view() -> Lighting {
    Lighting {
        tone_map: ToneMap::Clip,
        ..Default::default()
    }
}
fn rect(w: f32, h: f32) -> Quad {
    [Vec2::ZERO, vec2(w, 0.), vec2(w, h), vec2(0., h)]
}

#[test]
fn maps_corners_and_diagonal_crossing_through_a_perspective_pin() {
    let src = rect(100., 60.);
    let pin = [
        vec2(16., 16.),
        vec2(112., 16.),
        vec2(96., 80.),
        vec2(32., 80.),
    ];
    let h = Homography::between(src, pin).unwrap();
    let mirror = Homography::between(src, [pin[1], pin[0], pin[3], pin[2]]).unwrap();
    for (a, b) in src.into_iter().zip(pin) {
        assert!(h.map(a).unwrap().distance(b) < 1e-5);
        assert!(mirror.map(vec2(100. - a.x, a.y)).unwrap().distance(b) < 1e-5);
    }
    assert!(h.map(vec2(50., 30.)).unwrap().distance(vec2(64., 54.4)) < 1e-4);
    let p = vec2(80., 44.);
    assert!(h.then(h.inverse()).unwrap().map(p).unwrap().distance(p) < 1e-5);
}

#[test]
fn degenerate_pins_and_flat_or_collinear_features_fail_cleanly() {
    let mut bow = rect(50., 50.);
    bow.swap(2, 3);
    assert_eq!(
        Homography::between(bow, bow),
        Err(TrackingError::InvalidQuad)
    );
    bow[1].y = f32::NAN;
    assert_eq!(
        Homography::between(bow, bow),
        Err(TrackingError::InvalidQuad)
    );
    let tracker = PlanarTracker::default();
    let plate = Frame::new(50, 50).unwrap();
    assert_eq!(
        tracker.track(&plate, &plate, rect(50., 50.)),
        Err(TrackingError::Lost)
    );
    let pairs: Vec<_> = (0..10)
        .map(|i| (Vec2::splat(i as f32), vec2(i as f32, 4.)))
        .collect();
    assert!(tracker.estimate(&pairs).is_err());
}

#[test]
fn consensus_tolerates_false_matches_and_large_coordinates() {
    let plane = rect(1800., 800.).map(|p| p + vec2(5600., 3900.));
    let target = [
        vec2(120., 16.),
        vec2(1050., 70.),
        vec2(950., 700.),
        vec2(80., 620.),
    ];
    let motion = Homography::between(plane, target).unwrap();
    let mut pairs = Vec::new();
    for i in 0..90 {
        let a = plane[0] + vec2((i * 139 % 1780) as f32, (i * 277 % 800) as f32);
        let b = if i % 2 == 0 {
            motion.map(a).unwrap() + 0.15 * Vec2::from_angle(i as f32)
        } else {
            vec2((i * 633 % 991) as f32, (i * 51 % 633) as f32)
        };
        pairs.push((a, b));
    }
    let track = PlanarTracker::default().estimate(&pairs).unwrap();
    assert_eq!(track.inliers.len(), 45);
    assert!(track.rms < 0.25);
    for (p, q) in plane.into_iter().zip(target) {
        assert!(track.motion.map(p).unwrap().distance(q) < 0.5);
    }
}

#[test]
fn projective_overlay_filters_alpha_in_linear_space_and_preserves_picks() {
    let mut overlay = Frame::new(2, 1).unwrap();
    overlay
        .replace_rgba(&[255, 0, 0, 255, 0, 255, 0, 0])
        .unwrap();
    let mut plate = Frame::new(5, 1).unwrap();
    plate.enable_linear();
    plate.ids[1] = 8;
    plate.depth[1] = 0.3;
    corner_pin(&mut plate, &overlay, rect(3., 1.), 0.5, &view()).unwrap();
    assert_eq!(plate.rgba[7], 64);
    assert_eq!(plate.rgba[11], 0);
    assert_eq!(plate.rgba[15], 0);
    assert_eq!(plate.linear[1], Vec3::X);
    assert_eq!(plate.pick(1, 0).unwrap().depth, 0.3);
    assert_eq!(plate.pick(1, 0).unwrap().id, 8);
}

#[test]
fn a_small_moving_panel_is_visible_against_a_stronger_static_background() {
    let mut first = Frame::new(450, 280).unwrap();
    let mut state = 12345u32;
    let mut noise = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 24) as u8
    };
    for px in first.rgba.as_chunks_mut::<4>().0 {
        let v = noise();
        *px = [v, v, v, 255];
    }
    let mut second = first.clone();
    for y in 105..175 {
        for x in 126..226 {
            let i = 450 * y + x;
            let j = i + 13 + 450 * 8;
            let v = 70 + noise() / 2;
            first.rgba[4 * i..][..3].fill(v);
            second.rgba[4 * j..][..3].fill(v);
        }
    }
    let roi = rect(100., 70.).map(|p| p + vec2(126., 105.));
    let track = PlanarTracker::default()
        .track(&first, &second, roi)
        .unwrap();
    for p in roi {
        assert!(track.motion.map(p).unwrap().distance(p + vec2(13., 8.)) < 0.5);
    }
}

#[test]
fn tracks_a_warped_frame_with_exposure_change_and_partial_occlusion() {
    let mut plate = Frame::new(240, 170).unwrap();
    let mut state = 27u32;
    for _ in 0..300 {
        let mut random = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 12) as usize
        };
        let x = random() % 228;
        let y = random() % 158;
        let w = 3 + random() % 9;
        let h = 3 + random() % 9;
        let color = random() as u8;
        for j in y..y + h {
            for i in x..x + w {
                plate.rgba[4 * (j * 240 + i)..][..3].fill(color);
            }
        }
    }
    for px in plate.rgba.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    let front = rect(240., 170.);
    let target = [
        vec2(29., 15.),
        vec2(263., 6.),
        vec2(278., 172.),
        vec2(21., 187.),
    ];
    let mut warped = Frame::new(300, 200).unwrap();
    corner_pin(&mut warped, &plate, target, 1., &view()).unwrap();
    for (i, px) in warped.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let v = if (100..152).contains(&(i % 300)) {
            80
        } else {
            25 + px[0] / 2
        };
        px.copy_from_slice(&[v, v, v, 255]);
    }
    let settings = PlanarTracker::default();
    let track = settings.track(&plate, &warped, front).unwrap();
    assert_eq!(track, settings.track(&plate, &warped, front).unwrap());
    assert!(track.inliers.len() > 25);
    assert!(track.rms < 0.75);
    for (a, b) in front.into_iter().zip(target) {
        let p = track.motion.map(a).unwrap();
        assert!(p.distance(b) < 1.5, "{p:?} vs {b:?}");
    }
}

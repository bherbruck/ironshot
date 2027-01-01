use std::time::Duration;

use ironshot::{
    Frame, Lighting,
    animation::FrameRate,
    edit::{BlendMode, Clip, Timeline, Track, Transition},
    glam::Vec3,
};

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}

fn swatch(rgb: Vec3, alpha: u8, id: u32) -> Frame {
    let mut frame = Frame::new(2, 1).unwrap();
    frame.enable_linear();
    let p = frame.planes_mut();
    p.linear.unwrap().fill(rgb);
    p.rgba.fill(alpha);
    p.ids.fill(id);
    p.faces.fill(id + 10);
    p.depth.fill(id as f32 * 0.125);
    frame
}

fn composite(mode: BlendMode, opacity: f32, base: (Vec3, u8), top: (Vec3, u8)) -> Frame {
    let mut background = Track::default();
    background.push(Clip::new(0, ms(0)..ms(100))).unwrap();
    let mut foreground = Track::default();
    let mut layer = Clip::new(1, ms(0)..ms(100));
    layer.blend = mode;
    layer.opacity = opacity;
    foreground.push(layer).unwrap();
    let timeline = Timeline {
        tracks: vec![background, foreground],
    };
    let mut out = Frame::new(2, 1).unwrap();
    timeline
        .composite(ms(0), &mut out, &Lighting::default(), |i, _| {
            let (rgb, alpha) = [base, top][i];
            Some(swatch(rgb, alpha, i as u32 + 1))
        })
        .unwrap();
    out
}

#[test]
fn canonical_v1_names_round_trip_and_unknown_modes_fail() {
    let names = [
        "normal",
        "multiply",
        "screen",
        "overlay",
        "add",
        "difference",
        "soft_light",
        "darken",
        "lighten",
        "matte",
    ];
    assert_eq!(Clip::new(0, ms(0)..ms(1)).blend, BlendMode::Normal);
    assert_eq!(BlendMode::ALL.map(BlendMode::as_str), names);
    for mode in BlendMode::ALL {
        assert_eq!(mode.to_string().parse::<BlendMode>().unwrap(), mode);
    }
    for name in ["", "normal ", "soft-light", "Multiply", "unknown"] {
        assert!(name.parse::<BlendMode>().is_err());
    }
}

#[test]
fn straight_linear_blends_across_both_alpha_ramps_and_opacity() {
    // Known opaque results. For partial coverage, independently sum the
    // three disjoint regions (backdrop, shared, source) and unassociate.
    let b = Vec3::new(0.125, 0.75, 0.25);
    let s = Vec3::new(0.75, 0.25, 1.);
    let alphas = [0, 1, 64, 160, 255];
    for (mode, shared) in [
        (BlendMode::Normal, s),
        (BlendMode::Multiply, Vec3::new(0.09375, 0.1875, 0.25)),
        (BlendMode::Screen, Vec3::new(0.78125, 0.8125, 1.)),
        (BlendMode::Overlay, Vec3::new(0.1875, 0.625, 0.5)),
        (BlendMode::Add, Vec3::new(0.875, 1., 1.25)),
        (BlendMode::Difference, Vec3::new(0.625, 0.5, 0.75)),
        (BlendMode::SoftLight, Vec3::new(0.234375, 0.65625, 0.5)),
        (BlendMode::Darken, Vec3::new(0.125, 0.25, 0.25)),
        (BlendMode::Lighten, Vec3::new(0.75, 0.75, 1.)),
    ] {
        for ba in alphas {
            for sa in alphas {
                for opacity in [0., 0.625, 1.] {
                    let out = composite(mode, opacity, (b, ba), (s, sa));
                    let u = f32::from(ba) / 255.;
                    let v = f32::from(sa) / 255. * opacity;
                    let alpha = u + v - u * v;
                    assert!((f32::from(out.rgba()[3]) - 255. * alpha).abs() < 0.501);
                    let expected = if alpha == 0. {
                        Vec3::ZERO
                    } else {
                        (b * u * (1. - v) + shared * u * v + s * v * (1. - u)) / alpha
                    };
                    let actual = out.linear().unwrap()[0];
                    assert!(
                        actual.abs_diff_eq(expected, 1e-6),
                        "{mode} {ba} {sa} {opacity}: {actual} vs {expected}"
                    );
                }
            }
        }
    }
}

#[test]
fn hdr_survives_until_display_and_bounded_modes_only_clip_shared_area() {
    for (mode, expected) in [
        (BlendMode::Normal, 2.),
        (BlendMode::Add, 2.5625),
        (BlendMode::Multiply, 1.125),
        (BlendMode::Difference, 1.4375),
        (BlendMode::Screen, 1.),
        (BlendMode::Overlay, 1.),
        (BlendMode::SoftLight, 0.75),
    ] {
        let source = (Vec3::splat(2.), 255);
        let out = composite(mode, 1., (Vec3::splat(0.5625), 255), source);
        assert_eq!(out.linear().unwrap()[0], Vec3::splat(expected), "{mode}");
        assert_eq!(
            &out.rgba()[..4],
            &Lighting::default().rgba(Vec3::splat(expected))
        );
        let solo = composite(mode, 1., (Vec3::splat(7.), 0), source);
        assert_eq!(solo.linear().unwrap()[0], source.0);
    }
}

#[test]
fn matte_masks_backdrop_only_and_clears_invisible_picks() {
    let base = (Vec3::X * 3., 192);
    let mask = |opacity, alpha| composite(BlendMode::Matte, opacity, base, (Vec3::Z * 10., alpha));
    for (opacity, alpha, expected) in [(1., 255, 192), (0.5, 0, 96), (1., 64, 48), (0., 0, 192)] {
        let out = mask(opacity, alpha);
        assert_eq!(out.rgba()[3], expected);
        assert_eq!(out.linear().unwrap()[0], base.0);
        assert_eq!(out.ids()[0], 1);
        assert_eq!(out.faces()[0], 11);
        assert_eq!(out.depth()[0], 0.125);
    }
    let out = mask(1., 0);
    assert_eq!(&out.rgba()[..4], &[0; 4]);
    assert_eq!(out.linear().unwrap()[0], Vec3::ZERO);
    assert_eq!(out.ids()[0], 0);
    assert_eq!(out.faces()[0], 0);
    assert!(out.depth()[0].is_infinite());
}

#[test]
fn seeking_across_matte_fades_restores_picks_without_affecting_audio() {
    let mut bottom = Track::default();
    bottom.push(Clip::new(0, ms(0)..ms(100))).unwrap();
    let mut top = Track::default();
    let mut matte = Clip::new(1, ms(0)..ms(80));
    matte.blend = BlendMode::Matte;
    matte.picture_fades.fade_in = ms(20);
    matte.picture_fades.fade_out = ms(20);
    top.push(matte).unwrap();
    let sample = top.samples(ms(10)).next().unwrap();
    assert_eq!(sample.blend, BlendMode::Matte);
    assert_eq!((sample.opacity, sample.gain), (0.5, 1.));
    let timeline = Timeline {
        tracks: vec![bottom, top],
    };
    let mut out = Frame::new(2, 1).unwrap();
    for (time, alpha) in [(40, 0), (70, 128), (10, 128), (0, 255), (40, 0), (80, 255)] {
        timeline
            .composite(ms(time), &mut out, &Lighting::default(), |i, _| {
                if i == 0 {
                    Some(swatch(Vec3::Y, 255, 42))
                } else {
                    assert!(time > 0 && time < 80, "loaded inactive matte");
                    Some(swatch(Vec3::X, 0, 77))
                }
            })
            .unwrap();
        assert_eq!(out.rgba()[3], alpha);
        assert_eq!(out.ids()[0], if alpha == 0 { 0 } else { 42 });
        assert_eq!(
            out.linear().unwrap()[0],
            if alpha == 0 { Vec3::ZERO } else { Vec3::Y }
        );
    }
}

#[test]
fn transitions_blend_both_endpoints_against_the_same_backdrop() {
    let render = |effect: Option<Transition>, incoming: BlendMode| {
        let mut bottom = Track::default();
        bottom.push(Clip::new(0, ms(0)..ms(400))).unwrap();
        let mut top = Track::default();
        let mut a = Clip::new(1, ms(0)..ms(200));
        a.blend = BlendMode::Multiply;
        top.push(a).unwrap();
        let mut b = Clip::new(2, ms(100)..ms(300));
        b.blend = incoming;
        let now = match effect {
            Some(effect) => {
                top.push_with_transition(b, effect, FrameRate::new(10, 1).unwrap())
                    .unwrap();
                ms(100)
            }
            None => {
                top.push(b).unwrap();
                ms(150)
            }
        };
        let timeline = Timeline {
            tracks: vec![bottom, top],
        };
        let mut out = Frame::new(2, 1).unwrap();
        timeline
            .composite(now, &mut out, &Lighting::default(), |i, _| {
                let alpha = if i == 2 && incoming == BlendMode::Matte {
                    0
                } else {
                    255
                };
                Some(swatch(
                    Vec3::splat([0.5, 0.25, 0.375][i]),
                    alpha,
                    i as u32 + 1,
                ))
            })
            .unwrap();
        out
    };
    for effect in [Some(Transition::Dissolve), None] {
        let mid = render(effect, BlendMode::Add);
        assert_eq!(mid.linear().unwrap(), &[Vec3::splat(0.5); 2]);
        assert_eq!(mid.ids(), &[3, 3]);
        let masked = render(effect, BlendMode::Matte);
        assert_eq!(masked.rgba()[3], 128);
        assert_eq!(masked.linear().unwrap()[0], Vec3::splat(0.125));
        assert_eq!(masked.ids()[0], 2);
    }
    let wipe = render(Some(Transition::Wipe), BlendMode::Add);
    assert_eq!(
        wipe.linear().unwrap(),
        &[Vec3::splat(0.875), Vec3::splat(0.125)]
    );
    assert_eq!(wipe.faces(), &[13, 12]);
    let black = render(Some(Transition::Black), BlendMode::Add);
    assert_eq!(&black.rgba()[..4], &[0, 0, 0, 255]);
    assert_eq!(black.ids()[0], 0);
    let cut = render(Some(Transition::Cut), BlendMode::Add);
    assert_eq!(cut.linear().unwrap(), &[Vec3::splat(0.875); 2]);
}

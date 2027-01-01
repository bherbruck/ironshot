use super::*;

fn through(effect: Effect) -> Router {
    Router::new(
        vec![Bus {
            effects: vec![effect],
            ..Bus::default()
        }],
        0,
    )
    .unwrap()
}

fn send(pre_fader: bool) -> Send {
    Send {
        bus: 0,
        gain_db: Automation::default(),
        pre_fader,
    }
}

#[test]
fn interpolation_is_seekable_and_holds_endpoints() {
    for (curve, expected) in [
        (Curve::Hold, 0.),
        (Curve::Linear, 0.25),
        (Curve::Smooth, 0.15625),
    ] {
        let automation = Automation::new(vec![(3, 0.), (7, 1.)], curve).unwrap();
        assert_eq!(automation.value(50), 1.);
        assert_eq!(automation.value(4), expected);
        assert_eq!(automation.value(7), 1.);
        assert_eq!(automation.value(1), 0.);
    }
    assert!(Automation::new(vec![(0, 0.), (0, 1.)], Curve::Hold).is_err());
    assert!(Automation::constant(f32::NAN).is_err());
}

#[test]
fn skipping_initial_silence_preserves_absolute_automation() {
    let master = Bus {
        pan: Automation::new(vec![(0, -1.), (48_000, 1.)], Curve::Linear).unwrap(),
        ..Bus::default()
    };
    let mut router = Router::new_at(vec![master], 0, 36_000).unwrap();
    assert_eq!(router.process(&[[1., 1.]]).unwrap(), [0.5, 1.]);
}

#[test]
fn parallel_sends_tap_the_insert_before_or_after_balance() {
    let source = Bus {
        pan: Automation::constant(1.).unwrap(),
        sends: vec![send(true), send(false)],
        effects: vec![Effect::Compressor(Compressor {
            makeup_db: -20.,
            ratio: 1.,
            ..Compressor::default()
        })],
        ..Bus::default()
    };
    let mut mix = Router::new(vec![Bus::default(), source], 0).unwrap();
    let output = mix.process(&[[0.; 2], [1.; 2]]).unwrap();
    assert!((output[0] - 0.1).abs() < 1e-6);
    assert!((output[1] - 0.2).abs() < 1e-6);
    assert_eq!(mix.outputs()[0], output);
}

#[test]
fn key_only_bus_controls_compression_without_bleed() {
    let master = Bus {
        effects: vec![Effect::Compressor(Compressor {
            sidechain: Some(1),
            threshold_db: -20.,
            ratio: 2.,
            knee_db: 0.,
            attack_ms: 0.,
            release_ms: 0.,
            makeup_db: 0.,
        })],
        ..Bus::default()
    };
    let mut mix = Router::new(vec![master, Bus::default()], 0).unwrap();
    let result = mix.process(&[[0.5, 0.], [0., 1.]]).unwrap();
    assert!((result[0] - 0.5 * amplitude(-10.)).abs() < 1e-6);
    assert_eq!(result[1], 0.);
    assert_eq!(mix.process(&[[0.; 2]; 2]).unwrap(), [0.; 2]);
}

#[test]
fn rejects_sidechain_route_cycles_and_invalid_controls() {
    let keyed = Bus {
        output: Some(0),
        effects: vec![Effect::Compressor(Compressor {
            sidechain: Some(0),
            ..Default::default()
        })],
        ..Default::default()
    };
    assert!(matches!(
        Router::new(vec![Bus::default(), keyed], 0),
        Err(MixError::Cycle)
    ));
    let bad = Bus {
        pan: Automation::constant(2.).unwrap(),
        ..Default::default()
    };
    assert!(matches!(Router::new(vec![bad], 0), Err(MixError::Fader)));
    let mut router = Router::new(vec![Bus::default()], 0).unwrap();
    assert_eq!(router.process(&[]), Err(MixError::Input));
    assert_eq!(router.process(&[[f32::INFINITY; 2]]), Err(MixError::Input));
}

#[test]
fn delay_swaps_feedback_and_tracks_exact_sample_time() {
    let mut mix = through(Effect::Delay {
        time_ms: 1.,
        feedback: 0.5,
        ping_pong: true,
        wet: 1.,
    });
    for i in 0..145 {
        let dry = if i == 0 { [1., 0.] } else { [0.; 2] };
        let output = mix.process(&[dry]).unwrap();
        assert_eq!(
            output,
            match i {
                48 => [1., 0.],
                96 => [0., 0.5],
                144 => [0.25, 0.],
                _ => [0.; 2],
            }
        );
    }
}

#[test]
fn room_diffuses_a_mono_impulse_across_stereo_and_decays() {
    let mut mix = through(Effect::Reverb {
        decay_s: 0.25,
        damping: 0.3,
        wet: 1.,
    });
    let mut energy = [[0.; 2]; 2];
    for i in 0..48_000 {
        let frame = if i == 0 { [1., 0.] } else { [0.; 2] };
        let out = mix.process(&[frame]).unwrap();
        for c in 0..2 {
            energy[i / 24_000][c] += out[c] * out[c];
        }
    }
    assert!(energy[0].into_iter().all(|v| v > 0.));
    assert!(energy[1].into_iter().all(|v| v < 1e-8));
}

#[test]
fn highpass_impulse_integrates_to_zero() {
    let mut mix = through(Effect::HighPass { hz: 200. });
    let mut dc = mix.process(&[[1., 0.]]).unwrap()[0];
    for _ in 0..1_000 {
        dc += mix.process(&[[0.; 2]]).unwrap()[0];
    }
    assert!(dc.abs() < 1e-5);
}

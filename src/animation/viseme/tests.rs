use super::*;
use crate::animation::rig::{Joint, Skeleton};
use Viseme::*;

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}

fn cue(viseme: Viseme, start: u64, end: u64) -> TimedViseme {
    TimedViseme {
        viseme,
        start: ms(start),
        end: ms(end),
    }
}

#[test]
fn spelling_handles_digraphs_exceptions_and_closures() {
    for (word, expect) in [
        ("...!", &[][..]),
        ("Name", &[Dd, Eh, Mm]),
        ("BLOOD.", &[Mm, Dd, Ah, Dd]),
        ("you", &[Ee, Ooh]),
        ("to", &[Dd, Ooh]),
        ("should", &[Ch, Ooh, Dd]),
        ("talk", &[Dd, Ah, Dd]),
        ("moon", &[Mm, Ooh, Dd]),
        ("Move", &[Mm, Ooh, Fv]),
        ("blue", &[Mm, Dd, Ooh]),
        ("ship", &[Ch, Ee, Mm]),
        ("phone", &[Fv, Oh, Dd]),
        ("half", &[Ah, Fv]),
    ] {
        assert_eq!(word_visemes(word), expect, "{word}");
    }
}

#[test]
fn short_words_keep_bilabials_and_longer_vowels_get_time() {
    let words = [
        TimedWord {
            text: "name",
            start: ms(200),
            end: ms(270),
        },
        TimedWord {
            text: "moon",
            start: ms(500),
            end: ms(900),
        },
    ];
    let track = VisemeTrack::from_words(words, Options::default()).unwrap();
    assert_eq!(track.sample(ms(175)).dominant(), Mm);
    assert_eq!(track.sample(ms(350)).dominant(), Rest);
    assert_eq!(track.cues()[2].start, ms(600));
    assert_eq!(track.cues()[2].end, ms(800));
}

#[test]
fn anticipation_blending_and_pause_are_seekable() {
    let track = VisemeTrack::new(
        [cue(Ah, 400, 600), cue(Mm, 200, 400), cue(Aside, 900, 1080)],
        Options::default(),
    )
    .unwrap();
    let mid = track.sample(ms(382));
    assert!(mid.weight(Ah) > 0.45 && mid.weight(Mm) > 0.45);
    assert_eq!(track.sample(ms(170)).dominant(), Mm);
    assert_eq!(track.sample(ms(730)).dominant(), Rest);
    assert_eq!(track.sample(ms(1000)).dominant(), Aside);
    assert_eq!(mid, track.sample(ms(382)));
    for i in 0..1300 {
        let cue = track.sample(ms(i));
        assert!((cue.weights.iter().sum::<f32>() - 1.).abs() < 1e-6);
        assert!((0.0..=1.0).contains(&cue.blink));
    }
}

#[test]
fn eyes_blink_deterministically_during_silence() {
    let track = VisemeTrack::new([], Options::default()).unwrap();
    assert_eq!(track.sample(Duration::ZERO).blink, 0.);
    assert!((2800..3600).any(|i| track.sample(ms(i)).blink == 1.));
    assert_eq!(track.sample(Duration::MAX).dominant(), Rest);
}

#[test]
fn facial_bindings_layer_over_the_rig() {
    let rig = Skeleton::new([
        Joint::default(),
        Joint {
            parent: Some(0),
            ..Default::default()
        },
    ])
    .unwrap();
    let track = VisemeTrack::new([cue(Ah, 0, 400)], Options::default()).unwrap();
    let binding = FaceBinding {
        joint: 1,
        control: Control::Mouth(Ah),
        translation: Vec3::NEG_Y,
        rotation: Vec3::X * 0.2,
        ..Default::default()
    };
    let base = rig.bind_pose().unwrap();
    let cue = track.sample(ms(120));
    let solved = cue.apply(&base, &[binding]).unwrap();
    assert_eq!(solved.local_transforms()[1].translation, Vec3::NEG_Y);
    assert_eq!(base.local_transforms()[1].translation, Vec3::ZERO);
    assert_eq!(
        solved.local_transforms()[1].rotation,
        Quat::from_rotation_x(0.2)
    );
    assert!(matches!(
        cue.apply(
            &base,
            &[FaceBinding {
                joint: 2,
                ..binding
            }]
        ),
        Err(VisemeError::Joint(2))
    ));
}

#[test]
fn rejects_empty_and_overlapping_intervals() {
    assert!(VisemeTrack::new([cue(Ah, 1, 1)], Options::default()).is_err());
    assert!(VisemeTrack::new([cue(Oh, 2, 4), cue(Ee, 1, 3)], Options::default()).is_err());
}

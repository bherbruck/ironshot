use ironshot::animation::{
    speech::{Config, SpeechError, align, align_with},
    viseme::{Options, Viseme},
};
use std::time::Duration;

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}

// Gated, nonperiodic measurement noise. The quiet gaps have known positions.
fn bursts(rate: u32, spans_ms: &[(u32, u32)]) -> Vec<f32> {
    let mut state = 7_u32;
    (0..rate * 2)
        .map(|i| {
            let t = i * 1000 / rate;
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            if spans_ms.iter().any(|&(a, b)| (a..b).contains(&t)) {
                0.25 * (state as i32 as f32 / i32::MAX as f32)
            } else {
                0.
            }
        })
        .collect()
}

#[test]
fn estimates_frame_boundaries_across_sample_rates_and_settles_at_rest() {
    for rate in [8000, 11025, 44100, 48000] {
        let pcm = bursts(rate, &[(150, 430), (850, 1450)]);
        let fit = align(&pcm, rate, "Blue part.", Config::default()).unwrap();
        assert_eq!(fit.duration, ms(2000));
        assert_eq!(fit.words.len(), 2);
        assert_eq!(fit.words[0].word.text, "Blue");
        assert_eq!(fit.words[1].word.text, "part.");
        assert_eq!(fit.word_at(ms(210)).unwrap().word.text, "Blue");
        assert!(fit.word_at(ms(620)).is_none());
        assert_eq!(fit.word_at(ms(910)).unwrap().word.text, "part.");
        assert!(fit.word_at(ms(2000)).is_none());
        for (actual, expected) in [
            (fit.words[0].word.start, 150),
            (fit.words[0].word.end, 430),
            (fit.words[1].word.start, 850),
            (fit.words[1].word.end, 1450),
        ] {
            assert!(
                actual.abs_diff(ms(expected)) <= ms(20),
                "{rate} Hz: {actual:?}"
            );
        }
        assert_eq!(fit.pauses.len(), 3);
        assert!(fit.pauses[1].contains(&ms(630)));
        assert!(fit.cues().windows(2).all(|p| p[0].end <= p[1].start));
        assert!(fit.words.iter().all(|w| (0.0..=1.).contains(&w.confidence)));
        let track = fit.visemes(Options::default()).unwrap();
        let cue = track.sample(ms(970));
        assert_eq!(track.sample(ms(630)).dominant(), Viseme::Rest);
        assert_eq!(cue, track.sample(ms(970)));
        assert!((cue.weights.iter().sum::<f32>() - 1.).abs() < 1e-6);
    }
}

#[test]
fn a_moving_energy_valley_changes_the_word_cut() {
    let cut = |valley| {
        let pcm = bursts(16000, &[(0, valley), (valley + 50, 1000)]);
        let fit = align(&pcm, 16000, "go go", Config::default()).unwrap();
        assert_eq!(fit.pauses.len(), 1);
        fit.words[0].word.end
    };
    let a = cut(370);
    let b = cut(580);
    assert!(a < ms(450) && b > ms(550), "{a:?}..{b:?}");
}

#[test]
fn large_gap_splits_even_a_single_vowel_and_penalizes_fit() {
    let config = Config {
        pause: ms(90),
        ..Default::default()
    };
    let pcm = bursts(16000, &[(0, 140), (260, 400)]);
    let fit = align(&pcm, 16000, "a", config).unwrap();
    let clean = bursts(16000, &[(0, 280)]);
    let uninterrupted = align(&clean, 16000, "a", config).unwrap();
    assert!(fit.confidence < uninterrupted.confidence);
    assert_eq!(fit.cues().len(), 2);
    assert!(fit.word_at(ms(200)).is_none());
    let gap = fit.pauses[0].clone();
    assert_eq!(fit.cues()[0].end, gap.start);
    assert_eq!(fit.cues()[1].start, gap.end);
    let track = fit
        .visemes(Options {
            lead: Duration::ZERO,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(track.sample(ms(225)).dominant(), Viseme::Rest);
}

#[test]
fn custom_pronunciation_controls_shape_order() {
    let pcm = bursts(16000, &[(0, 520)]);
    let custom = [Viseme::Fv, Viseme::Eh, Viseme::Dd];
    let fit = align_with(&pcm, 16000, "φ", Config::default(), |word| {
        assert_eq!(word, "φ");
        custom.to_vec()
    })
    .unwrap();
    assert_eq!(
        fit.cues().iter().map(|c| c.viseme).collect::<Vec<_>>(),
        custom
    );
    assert!(fit.cues().iter().all(|c| c.end > c.start));
}

#[test]
fn rejects_bad_input_silence_and_impossible_word_counts() {
    let error =
        |pcm: &[f32], rate, words: &str| align(pcm, rate, words, Config::default()).unwrap_err();
    assert_eq!(error(&[], 0, "Hi"), SpeechError::Audio);
    assert_eq!(error(&[f32::NAN], 16000, "Hi"), SpeechError::Audio);
    assert_eq!(error(&[], 16000, "Hi"), SpeechError::Silence);
    assert_eq!(error(&[], 16000, " ...  "), SpeechError::Transcript);
    assert_eq!(error(&[], 16000, &"a ".repeat(1025)), SpeechError::Capacity);
    let mut impulse = vec![0.; 16000];
    impulse[4000] = 1.;
    assert_eq!(error(&impulse, 16000, "Hi"), SpeechError::Silence);
    let short = bursts(16000, &[(10, 80)]);
    assert_eq!(
        error(&short, 16000, "too many words"),
        SpeechError::TooShort
    );
}

#[test]
fn partial_last_frame_preserves_the_recording_duration() {
    let mut pcm = bursts(11025, &[(0, 1000)]);
    pcm.truncate(5150);
    let result = align(&pcm, 11025, "Me", Config::default()).unwrap();
    assert_eq!(result.cues().last().unwrap().end, result.duration);
    assert_eq!(result.duration, Duration::from_secs_f64(5150. / 11025.));
}

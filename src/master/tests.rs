use super::*;

#[test]
fn empty_and_silent_input_is_unchanged() {
    for frames in [0, 1, RATE] {
        let mut pcm = vec![[0.0; 2]; frames];
        let report = normalize(&mut pcm, -16.0, -1.0).unwrap();
        assert_eq!(report.before, report.after);
        assert_eq!(report.after.integrated_lufs, None);
        assert_eq!(report.after.true_peak_dbtp, f32::NEG_INFINITY);
        assert!(pcm.iter().all(|frame| *frame == [0.; 2]));
    }
}

// Analytical calibration fixture from Bloodshot's meter tests. Used only
// for numerical assertions, never written to disk or played.
fn calibration(level: f32) -> Vec<[f32; 2]> {
    (0..RATE)
        .map(|i| {
            let phase = std::f64::consts::TAU * 997.0 * i as f64 / RATE as f64;
            [phase.sin() as f32 * level; 2]
        })
        .collect()
}

#[test]
fn calibration_checks_k_weighting_stereo_sum_and_target() {
    let mut pcm = calibration(0.1);
    let r = normalize(&mut pcm, -16.0, -1.0).unwrap();
    let input = r.before.integrated_lufs.unwrap();
    assert!((input + 20.0).abs() < 0.08, "{input} LUFS");
    assert!((r.gain_db - 4.0).abs() < 0.08);
    assert_eq!(r.reduction_db, 0.0);
    assert!((r.after.integrated_lufs.unwrap() + 16.0).abs() < 0.001);
    assert!(r.after.true_peak_dbtp <= -1.0);
    for f in &mut pcm {
        f[1] = 0.0;
    }
    let one = measure(&pcm).unwrap();
    assert!((one.integrated_lufs.unwrap() + 19.0103).abs() < 0.001);
}

#[test]
fn both_gates_and_incomplete_windows() {
    let mut quiet = calibration(1e-5);
    assert_eq!(measure(&quiet).unwrap().integrated_lufs, None);
    let mut pcm = calibration(0.1);
    let short = measure(&pcm[..RATE * 4 / 10 - 1]).unwrap();
    assert_eq!(short.integrated_lufs, None);
    assert!(short.true_peak_dbtp.is_finite());
    let original = measure(&pcm).unwrap().integrated_lufs;
    pcm.extend([[0.8, 0.8]; 111]);
    assert_eq!(measure(&pcm).unwrap().integrated_lufs, original);
    pcm.truncate(RATE);
    // This section is above the absolute gate but below the relative gate.
    quiet.iter_mut().for_each(|f| *f = [f[0] * 100.; 2]);
    pcm.extend(quiet);
    let loudness = measure(&pcm).unwrap().integrated_lufs.unwrap();
    // The three crossing windows carry 3/4, 1/2 and 1/4 of a loud block.
    let expected = original.unwrap() + 10. * (8.5_f32 / 10.).log10();
    assert!(
        (loudness - expected).abs() < 0.02,
        "got {loudness}, expected {expected}"
    );
}

#[test]
fn intersample_peaks_are_limited_even_when_samples_fit() {
    let mut pcm = [[0.8, -0.4]; 2];
    let r = normalize(&mut pcm, -16., -1.).unwrap();
    assert!(r.before.sample_peak_dbfs < -1.);
    assert!(r.before.true_peak_dbtp > -1.);
    assert!(r.after.true_peak_dbtp <= -1.);
    assert!(r.reduction_db > 0.0);
    assert_eq!(r.before.integrated_lufs, None);
    assert_eq!(r.gain_db, 0.);
    assert_eq!(r.after, measure(&pcm).unwrap());
    assert_eq!(pcm[0][0], -2. * pcm[0][1]);
}

#[test]
fn limiter_is_linked_looks_ahead_and_releases() {
    let mut pcm = vec![[0.02, -0.01]; RATE / 3];
    let hit = 1200;
    pcm[hit] = [3., -1.5];
    let r = normalize(&mut pcm, -16., -2.).unwrap();
    assert_eq!(r.before.clipped_samples, 2);
    assert_eq!(r.after.clipped_samples, 0);
    assert!(r.after.true_peak_dbtp <= -2.0);
    assert!(r.after.sample_peak_dbfs <= -2.0);
    assert_eq!(pcm[0][0], 0.02);
    assert!(pcm[hit - 50][0] < pcm[0][0]);
    assert!(pcm.last().unwrap()[0] > pcm[hit + 10][0]);
    assert!(pcm.iter().all(|[l, r]| *l == -2.0 * r));
}

#[test]
fn ducking_anticipates_onset_and_recovers_with_short_sidechain() {
    let mut bed = vec![[0.4, 0.2]; RATE];
    let mut sidechain = vec![[0.; 2]; 4800];
    sidechain[2400..].fill([0.4, 0.0]);
    duck(&mut bed, &sidechain, DuckConfig::default()).unwrap();
    assert_eq!(bed[0], [0.4, 0.2]);
    assert!(bed[2300][0] < 0.35);
    assert!((bed[4799][0] - 0.4 * amplitude(-8.) as f32).abs() < 0.001);
    assert!(bed.last().unwrap()[0] > 0.39);
    assert!(bed.iter().all(|[l, r]| *l == 2.0 * r));
}

#[test]
fn invalid_input_never_partially_modifies_audio() {
    let mut pcm = [[0.5, 0.2], [f32::INFINITY, 0.]];
    let original = pcm;
    assert_eq!(normalize(&mut pcm, -16., -1.), Err(MasterError::Sample(1)));
    assert_eq!(pcm, original);
    assert_eq!(normalize(&mut pcm, f32::NAN, -1.), Err(MasterError::Target));
    assert_eq!(normalize(&mut pcm, -16., 1.), Err(MasterError::Ceiling));
    let mut bed = [[0.5, 0.5]; 2];
    assert_eq!(
        duck(&mut bed, &pcm, DuckConfig::default()),
        Err(MasterError::Sample(1))
    );
    assert_eq!(bed, [[0.5, 0.5]; 2]);
}

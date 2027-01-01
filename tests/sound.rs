#![cfg(feature = "cli")]
use std::{fs, path::Path, process::Command};

fn mix(dir: &Path, name: &str, args: &[&str]) -> Vec<u8> {
    let status = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args([
            "--project",
            "edit.json",
            "--fps",
            "29",
            "--width",
            "32",
            "--height",
            "32",
            "-o",
            name,
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success());
    let decoded = Command::new("ffmpeg")
        .current_dir(dir)
        .args([
            "-v", "error", "-i", name, "-map", "0:a:0", "-f", "s24le", "-",
        ])
        .output()
        .unwrap();
    assert!(decoded.status.success());
    decoded.stdout
}

#[test]
#[ignore = "requires ffmpeg on PATH"]
fn project_sound_is_aligned_across_fractional_samples_and_video() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // Two short measurement impulses on a single channel.
    let mut test = vec![0u8; 48000 * 4];
    for offset in [0, 9000] {
        test[4 * offset..4 * offset + 2].copy_from_slice(&8192i16.to_le_bytes());
    }
    fs::write(dir.join("test.raw"), test).unwrap();
    assert!(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args([
                "-v",
                "error",
                "-f",
                "s16le",
                "-ac",
                "2",
                "-ar",
                "48000",
                "-i",
                "test.raw",
                "local.wav"
            ])
            .status()
            .unwrap()
            .success()
    );
    fs::write(dir.join("edit.json"),r#"{"tracks":[[{"start":0,"end":29}]],
        "sound":[[{"input":"local.wav","start":1,"end":20,"gain_db":-6}],
                 [{"input":"local.wav","start":15,"end":29,"fade_in":1,"keys":[[0,0.25],[14,0]]}]]}"#).unwrap();
    let full = mix(dir, "mix.wav", &[]);
    assert_eq!(full.len(), 48000 * 6);
    assert!(full[..1655 * 6].iter().all(|b| *b == 0));
    assert!(full[1655 * 6..1657 * 6].iter().any(|b| *b != 0));
    assert!(full[30000 * 6..].iter().any(|b| *b != 0));
    let mut stitched = mix(dir, "first.wav", &["--limit", "11"]);
    stitched.extend(mix(dir, "second.wav", &["--at", "11"]));
    assert_eq!(stitched.len(), full.len());
    assert!(stitched == full);
    let mov = mix(dir, "clip.mov", &["--at", "8", "--limit", "4"]);
    let boundary = |i: usize| (i * 48000).div_ceil(29) * 6;
    assert!(mov == full[boundary(8)..boundary(12)]);
}

// Test-only PCM. Both channels carry the same measurement signal.
fn fixture(dir: &Path, mono: impl Iterator<Item = i16>) {
    let bytes: Vec<_> = mono
        .flat_map(|v| [v, v])
        .flat_map(i16::to_le_bytes)
        .collect();
    fs::write(dir.join("fixture.raw"), bytes).unwrap();
    let status = Command::new("ffmpeg")
        .current_dir(dir)
        .args([
            "-v",
            "error",
            "-f",
            "s16le",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-i",
            "fixture.raw",
            "fixture.wav",
        ])
        .status()
        .unwrap();
    assert!(status.success());
}

fn stereo(bytes: &[u8], index: usize) -> [f32; 2] {
    std::array::from_fn(|c| {
        let i = index * 6 + c * 3;
        let raw = i32::from_le_bytes([0, bytes[i], bytes[i + 1], bytes[i + 2]]);
        raw as f32 / 2_147_483_648.
    })
}

#[test]
#[ignore = "requires ffmpeg on PATH"]
fn triggers_align_onsets_mix_tails_and_measure_the_delivered_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fixture(
        dir,
        (0..80).map(|i| if i == 4 || i == 12 { 4096 } else { 0 }),
    );
    fs::write(
        dir.join("edit.json"),
        r#"{
        "tracks":[[{"start":0,"end":29}]],
        "sound":[[{"input":"fixture.wav","start":0,"end":29,"bpm":120,
            "align_onset":true,"triggers":[
                {"beat":0.25,"pan":-1,"pitch":2},
                {"sample":6000,"pan":1},
                {"frame":8,"gain_db":-6}
            ]}]]
    }"#,
    )
    .unwrap();
    let full = mix(dir, "mix.wav", &["--qa-report", "report.json"]);
    assert_eq!(stereo(&full, 5999), [0., 0.]);
    let [l, r] = stereo(&full, 6000);
    assert!((l - r).abs() < 1e-6 && l > 0.17);
    assert_eq!(stereo(&full, 6004), [l, 0.]);
    assert_eq!(stereo(&full, 6008), [0., r]);
    assert!((stereo(&full, (8usize * 48_000).div_ceil(29))[0] - 0.06265).abs() < 1e-4);
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["frames"], 48_000);
    assert_eq!(report["first_signal_sample"], 6000);
    assert_eq!(report["clipped_samples"], 0);
    assert_eq!(report["loop_seam_delta"], 0.);
    let probe = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(["listen", "mix.wav"])
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&probe.stdout).unwrap(),
        report
    );
}

#[test]
#[ignore = "requires ffmpeg on PATH"]
fn ducking_primes_before_the_key_and_matches_stitched_seeks() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // Binary noise has constant power. The measured gain can be read
    // directly from the magnitude of either channel.
    let mut state = 27u32;
    fixture(
        dir,
        (0..48_000).map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if state >> 31 == 0 { 4096 } else { -4096 }
        }),
    );
    fs::write(
        dir.join("edit.json"),
        r#"{
        "tracks":[[{"start":0,"end":29}]],
        "sound":[
            [{"input":"fixture.wav","start":0,"end":29,"pan":-1,
              "duck":{"track":1,"depth_db":-12,"release_ms":35}}],
            [{"input":"fixture.wav","start":8,"end":15,"pan":1}]
        ]
    }"#,
    )
    .unwrap();
    let full = mix(dir, "mix.wav", &[]);
    let baseline = stereo(&full, 4000)[0].abs();
    assert!(baseline > 0.17);
    let onset = (8usize * 48_000).div_ceil(29);
    assert!(stereo(&full, onset - 100)[0].abs() < 0.9 * baseline);
    assert!(stereo(&full, 19000)[0].abs() < 0.26 * baseline);
    assert!(stereo(&full, 19000)[1].abs() > 0.);
    assert!(stereo(&full, 45000)[0].abs() > 0.99 * baseline);
    let mut stitched = mix(dir, "first.wav", &["--limit", "8"]);
    stitched.extend(mix(dir, "middle.wav", &["--at", "8", "--limit", "4"]));
    stitched.extend(mix(dir, "last.wav", &["--at", "12"]));
    assert!(stitched == full);
}

#[test]
#[ignore = "requires ffmpeg on PATH"]
fn bus_routing_preserves_echoes_across_partial_exports() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fixture(dir, std::iter::once(4096).chain(std::iter::repeat_n(0, 31)));
    fs::write(
        dir.join("edit.json"),
        r#"{
            "tracks":[[{"start":0,"end":29}]],
            "sound":[[{"input":"fixture.wav","start":0,"end":1,"bus":"dry",
                "pan_keys":[[0,-1],[1,0]],"gain_keys":[[0,0],[1,-20]]}]],
            "mix":{"buses":[
                {"name":"echo","effects":[
                    {"type":"delay","time_ms":200,"feedback":0.5,"ping_pong":true}]},
                {"name":"dry","sends":[{"bus":"echo","gain_db":-20}]}
            ]}
        }"#,
    )
    .unwrap();
    let full = mix(dir, "mix.wav", &[]);
    assert_eq!(stereo(&full, 0), [0.125, 0.]);
    assert!((stereo(&full, 9600)[0] - 0.0125).abs() < 1e-6);
    assert!((stereo(&full, 19200)[1] - 0.00625).abs() < 1e-6);
    let split = (3usize * 48_000).div_ceil(29);
    let tail = mix(dir, "tail.wav", &["--at", "3"]);
    assert!(tail == full[split * 6..]);
}

#[test]
#[ignore = "requires ffmpeg on PATH"]
fn standalone_mix_routes_repeated_audio_in_argument_order() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fixture(dir, std::iter::once(4096).chain(std::iter::repeat_n(0, 31)));
    fs::write(
        dir.join("edit.json"),
        r#"{"tracks":[[{"start":0,"end":2}]]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("mix.json"),
        r#"{
        "routes":["left","right"],
        "buses":[{"name":"right","pan":1,"gain_db":-20},{"name":"left","pan":-1}]
    }"#,
    )
    .unwrap();
    let full = mix(
        dir,
        "mix.wav",
        &[
            "--mix",
            "mix.json",
            "--audio",
            "fixture.wav",
            "--audio",
            "fixture.wav",
        ],
    );
    let [l, r] = stereo(&full, 0);
    assert_eq!(l, 0.125);
    assert!((r - 0.0125).abs() < 1e-6);
}

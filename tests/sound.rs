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

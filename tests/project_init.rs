#![cfg(feature = "cli")]
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn init(dir: &Path, args: &[&str], ok: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(["project", "init"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        ok,
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    if !ok {
        return Value::Null;
    }
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], true);
    assert_eq!(report["revision"].as_str().unwrap().len(), 64);
    let saved: Value =
        serde_json::from_slice(&fs::read(report["out"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(saved, report["project"]);
    report
}

fn still(dir: &Path, name: &str, w: u32) {
    image::RgbaImage::from_pixel(w, 16, image::Rgba([12, 89, 145, 255]))
        .save(dir.join(name))
        .unwrap();
}

#[test]
fn sequences_rebase_and_use_independent_source_clocks() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("take")).unwrap();
    for i in 1..=5 {
        still(dir, &format!("take/frame_{i:04}.png"), 16);
    }
    still(dir, "take/frame_9.png", 16);
    still(dir, "poster.png", 32);
    let doc = init(
        dir,
        &[
            "poster.png",
            "take/frame_%04d.png",
            "--size",
            "32x16",
            "--source-rate",
            "25",
            "--still-frames",
            "6",
            "-o",
            "cuts/first.json",
        ],
        true,
    );
    assert_eq!(doc["frames"], 18);
    assert_eq!(doc["rate"], "60");
    assert_eq!(doc["size"], json!([32, 16]));
    let cut = &doc["project"];
    assert_eq!(cut["media"]["src1"], "../poster.png");
    assert_eq!(
        cut["media"]["src2"],
        json!({"type":"image_sequence","pattern":"../take/frame_%04d.png","rate":"25","frame_origin":1,"count":5})
    );
    assert_eq!(
        cut["clips"][1],
        json!({"id":"clip2","src":"src2","track":0,"at":6,"in":0,"duration":12})
    );
    let pic = init(
        dir,
        &[
            "take/frame_####.png",
            "--rate",
            "24",
            "--source-rate",
            "25",
            "--picture-clock",
            "--out",
            "pictures.json",
        ],
        true,
    );
    assert_eq!(pic["frames"], 5);
    assert_eq!(pic["project"]["clips"][0]["clock"], "pictures");
}

#[test]
fn signed_padded_sequences_keep_the_actual_files_and_tail() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("shot#1")).unwrap();
    for file in ["n_-0001.png", "n_0000.png"] {
        still(dir, &format!("shot#1/{file}"), 16);
    }
    let pattern = "shot#1/n_%04d.png";
    let a = init(dir, &[pattern, "--source-rate", "25", "-o", "a.json"], true);
    assert_eq!(a["frames"], 4);
    let media = &a["project"]["media"]["src1"];
    assert_eq!(media["frame_origin"], -1);
    assert_eq!(
        media["files"],
        json!(["shot#1/n_-0001.png", "shot#1/n_0000.png"])
    );
    let b = init(
        dir,
        &[
            pattern,
            "--source-rate",
            "25",
            "--include-tail",
            "-o",
            "b.json",
        ],
        true,
    );
    assert_eq!(b["frames"], 5);
}

#[test]
fn exr_sequences_keep_hdr_files_and_support_unpadded_numbers() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for index in 9..=11 {
        exr::prelude::write_rgba_file(dir.join(format!("pass.{index}.exr")), 16, 16, |_, _| {
            (3.0f32, 0.5f32, 0.25f32, 1.0f32)
        })
        .unwrap();
    }
    let report = init(
        dir,
        &["pass.%d.exr", "--rate", "24000/1001", "-o", "hdr.json"],
        true,
    );
    assert_eq!(report["frames"], 3);
    assert_eq!(
        report["project"]["media"]["src1"],
        json!({
            "type":"exr_sequence","frame_origin":9,"count":3,
            "pattern":"pass.%d.exr","rate":"24000/1001"
        })
    );
}

#[test]
fn still_defaults_child_retiming_and_bin_only() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    still(dir, "cover.png", 16);
    let poster = init(
        dir,
        &["cover.png", "--rate", "30000/1001", "-o", "poster.json"],
        true,
    );
    assert_eq!(poster["frames"], 90);
    assert_eq!(poster["size"], json!([1920, 1080]));
    let child = init(
        dir,
        &["poster.json", "--rate", "24", "-o", "nested/cut.json"],
        true,
    );
    assert_eq!(child["frames"], 73);
    assert_eq!(
        child["project"]["media"]["src1"],
        json!({"type":"comp","path":"../poster.json"})
    );
    assert_eq!(child["project"]["clips"][0]["audio"], false);
    let bin = init(dir, &["cover.png", "--bin-only", "-o", "bin.json"], true);
    assert_eq!(bin["frames"], 0);
    assert_eq!(bin["project"]["clips"], json!([]));
    assert_eq!(bin["project"]["media"]["src1"], "cover.png");
    init(
        dir,
        &["cover.png", "--match-source", "-o", "not-video.json"],
        false,
    );
}

#[test]
fn failures_keep_inputs_and_previous_project_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    still(dir, "f_01.png", 16);
    still(dir, "f_03.png", 16);
    let old = init(dir, &["f_01.png", "-o", "edit.json"], true);
    let edit = dir.join("edit.json");
    let original = fs::read(&edit).unwrap();
    init(dir, &["f_03.png", "-o", "edit.json"], false);
    init(dir, &["f_##.png", "--replace", "-o", "edit.json"], false);
    still(dir, "f_02.png", 32);
    init(dir, &["f_##.png", "--replace", "-o", "edit.json"], false);
    init(dir, &["edit.json", "--replace", "-o", "edit.json"], false);
    assert_eq!(fs::read(&edit).unwrap(), original);
    let pic = fs::read(dir.join("f_01.png")).unwrap();
    init(dir, &["edit.json", "--replace", "-o", "f_01.png"], false);
    assert_eq!(fs::read(dir.join("f_01.png")).unwrap(), pic);
    for (flag, value) in [
        ("--size", "17x18"),
        ("--rate", "241"),
        ("--source-rate", "0"),
        ("--still-frames", "0"),
    ] {
        init(dir, &["f_01.png", flag, value, "-o", "bad.json"], false);
        assert!(!dir.join("bad.json").exists());
    }
    let new = init(dir, &["f_03.png", "--replace", "-o", "edit.json"], true);
    assert_ne!(old["revision"], new["revision"]);
}

#[test]
#[ignore = "requires ffmpeg and ffprobe"]
fn movie_uses_rotated_display_size_ntsc_clock_and_independent_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let ffmpeg = |args: &[&str]| {
        assert!(
            Command::new("ffmpeg")
                .current_dir(dir)
                .args(["-v", "error"])
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=s=64x32:r=30000/1001",
        "-frames:v",
        "30",
        "-c:v",
        "mpeg4",
        "raw.mp4",
    ]);
    ffmpeg(&[
        "-display_rotation:v:0",
        "90",
        "-i",
        "raw.mp4",
        "-c",
        "copy",
        "portrait.mp4",
    ]);
    ffmpeg(&["-f", "lavfi", "-i", "anullsrc", "-t", "1", "silence.wav"]);
    let first = init(
        dir,
        &[
            "silence.wav",
            "portrait.mp4",
            "--match-source",
            "-o",
            "matched.json",
        ],
        true,
    );
    assert_eq!(first["size"], json!([32, 64]));
    assert_eq!(first["rate"], "30000/1001");
    assert_eq!(first["project"]["clips"][0]["duration"], 29);
    assert_eq!(first["project"]["clips"][1]["duration"], 30);
    let fast = init(
        dir,
        &[
            "portrait.mp4",
            "--match-source",
            "--rate",
            "60",
            "-o",
            "fast.json",
        ],
        true,
    );
    assert_eq!(fast["frames"], 60);
    assert_eq!(fast["size"], json!([32, 64]));
    let exact = init(
        dir,
        &[
            "portrait.mp4",
            "--match-source",
            "--size",
            "96x48",
            "--picture-clock",
            "-o",
            "exact.json",
        ],
        true,
    );
    assert_eq!(exact["frames"], 30);
    assert_eq!(exact["size"], json!([96, 48]));
    assert_eq!(exact["rate"], "30000/1001");
    assert_eq!(exact["project"]["clips"][0]["clock"], "pictures");
}

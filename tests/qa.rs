#![cfg(feature = "cli")]
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
fn run(dir: &Path, args: &[&str], success: bool) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        success,
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}
fn lines(data: &[u8]) -> Vec<Value> {
    std::str::from_utf8(data)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}
#[test]
fn report_and_offline_checks_agree() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    run(
        dir,
        &[
            "--frames",
            "4",
            "--width",
            "80",
            "--height",
            "60",
            "--qa-report",
            "report.jsonl",
            "-o",
            "frames",
        ],
        true,
    );
    let report = lines(&fs::read(dir.join("report.jsonl")).unwrap());
    let offline = lines(&run(dir, &["qa", "frames", "--loop"], true).stdout);
    assert_eq!(report.len(), 5);
    for (a, b) in report.iter().zip(&offline).take(4) {
        assert_eq!(a["metrics"], b["metrics"]);
        assert!(!a["parts"].as_object().unwrap().is_empty());
    }
    assert_eq!(report[4]["seam"], offline[4]["seam"]);
    assert!(offline[4]["pass"].as_bool().unwrap());
    run(dir, &["qa", "frames", "--frozen"], false);
    let first = "frames/f000000.png";
    run(
        dir,
        &["measure", first, first, "--max-mae", "0", "--min-ssim", "1"],
        true,
    );
    run(
        dir,
        &["measure", first, "frames/f000002.png", "--max-mae", "0"],
        false,
    );
    run(dir, &["--qa-report", "report.jsonl", "--bench"], false);
}

#[test]
fn numbered_frames_sort_numerically_and_detect_missing_frames() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for n in [10, 9, 11] {
        let im = image::RgbaImage::from_pixel(
            2,
            1,
            image::Rgba([if n == 10 { 255 } else { 0 }, 0, 0, 255]),
        );
        im.save(dir.join(format!("a{n}.png"))).unwrap();
    }
    let items = lines(&run(dir, &["qa", ".", "--max-pop", "5"], false).stdout);
    assert_eq!(items[0]["frame"], 9);
    assert_eq!(items[3]["problems"][0], serde_json::json!([10, "pop"]));
    fs::remove_file(dir.join("a10.png")).unwrap();
    run(dir, &["qa", "."], false);
}
#[test]
fn exr_sequences_keep_linear_alpha_and_frame_numbers() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    run(
        dir,
        &[
            "--frames",
            "3",
            "--width",
            "80",
            "--height",
            "60",
            "--at",
            "7",
            "--transparent",
            "--exr-sequence",
            "-o",
            "layers",
        ],
        true,
    );
    assert_eq!(fs::read_dir(dir.join("layers")).unwrap().count(), 3);
    for i in 7..10 {
        assert!(dir.join(format!("layers/f{i:06}.exr")).is_file());
    }
    fs::write(
        dir.join("plate.json"),
        r#"{"tracks":[[{"plate":"layers/f######.exr","first":7,"start":0,"end":3}]]}"#,
    )
    .unwrap();
    run(
        dir,
        &[
            "--width",
            "80",
            "--height",
            "60",
            "--project",
            "plate.json",
            "--at",
            "1",
            "-o",
            "plate.png",
        ],
        true,
    );
    run(
        dir,
        &[
            "--width",
            "80",
            "--height",
            "60",
            "--frames",
            "3",
            "--at",
            "8",
            "--transparent",
            "-o",
            "source.png",
        ],
        true,
    );
    let a = image::open(dir.join("plate.png")).unwrap().into_rgba8();
    let b = image::open(dir.join("source.png")).unwrap().into_rgba8();
    assert!(a.pixels().any(|p| p[3] == 255));
    assert!(a.pixels().any(|p| p[3] == 0));
    assert!(a.pixels().zip(b.pixels()).all(|(u, v)| u[3] == v[3]));
    run(
        dir,
        &["--exr-sequence", "--grain", "0.3", "-o", "fx"],
        false,
    );
    run(dir, &["--exr-sequence", "-o", "still.png"], false);
}

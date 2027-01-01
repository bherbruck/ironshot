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

// Different prefixes and padding. The sequences cross the 9 -> 10 boundary
// so matching by lexical filename order would pair the wrong frames.
fn sequences(dir: &Path, frames: &[(u8, u8)]) {
    fs::create_dir(dir.join("preview")).unwrap();
    fs::create_dir(dir.join("baseline")).unwrap();
    for (i, &(actual, target)) in frames.iter().enumerate() {
        let n = i + 9;
        for (name, gray) in [
            (format!("preview/shot{n:06}.png"), actual),
            (format!("baseline/ref{n}.png"), target),
        ] {
            image::RgbaImage::from_pixel(1, 1, image::Rgba([gray, gray, gray, 255]))
                .save(dir.join(name))
                .unwrap();
        }
    }
}

fn compare(dir: &Path, options: &[&str], pass: bool) -> Vec<Value> {
    let mut args = vec!["qa", "preview", "--reference", "baseline"];
    args.extend_from_slice(options);
    let rows = lines(&run(dir, &args, pass).stdout);
    assert_eq!(rows.last().unwrap()["pass"], pass);
    rows
}

fn near(value: &Value, expected: f64) {
    assert!(
        (value.as_f64().unwrap() - expected).abs() < 1e-9,
        "{value} vs {expected}"
    );
}

#[test]
fn comparison_tracks_signed_motion_and_ignores_constant_bias() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    sequences(dir, &[(0, 200), (200, 0), (230, 30), (200, 200)]);
    let rows = compare(
        dir,
        &["--max-mae", "200", "--max-temporal-mae", "400"],
        true,
    );
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0]["frame"], 9);
    assert_eq!(rows[0].get("temporal_mae"), Some(&Value::Null));
    // Equal and opposite changes add. Equal forward changes cancel despite
    // the visible 200 level offset persisting between frames 10 and 11.
    for (row, expected) in rows[1..4].iter().zip([400., 0., 200.]) {
        near(&row["temporal_mae"], expected);
    }
    let still = run(
        dir,
        &["measure", "preview/shot000011.png", "baseline/ref11.png"],
        true,
    );
    assert_eq!(rows[2]["difference"], lines(&still.stdout)[0]["difference"]);
    let summary = &rows[4]["comparison"];
    near(&summary["mean_mae"], 150.);
    near(&summary["max_mae"], 200.);
    assert_eq!(summary["max_mae_frame"], 9);
    near(&summary["mean_temporal_mae"], 200.);
    near(&summary["max_temporal_mae"], 400.);
    assert_eq!(summary["max_temporal_mae_frame"], 10);
    assert_eq!(summary.get("seam_temporal_mae"), Some(&Value::Null));
    let ssim = rows[..4]
        .iter()
        .map(|r| r["difference"]["block_ssim"].as_f64().unwrap());
    near(&summary["mean_block_ssim"], ssim.sum::<f64>() / 4.);
    near(
        &summary["min_block_ssim"],
        2.55_f64.powi(2) / (40000. + 2.55_f64.powi(2)),
    );
    assert_eq!(summary["min_block_ssim_frame"], 9);
    let failed = compare(dir, &["--max-temporal-mae", "399"], false);
    assert_eq!(
        failed[4]["problems"],
        serde_json::json!([[10, "temporal_mae"]])
    );
}

#[test]
fn loop_gate_includes_return_to_first_frame() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    sequences(dir, &[(0, 0), (20, 10), (40, 20)]);
    compare(dir, &["--max-temporal-mae", "10"], true);
    let rows = compare(dir, &["--loop", "--max-temporal-mae", "10"], false);
    assert_eq!(rows[0].get("temporal_mae"), Some(&Value::Null));
    let summary = &rows[3]["comparison"];
    near(&summary["mean_temporal_mae"], 40. / 3.);
    near(&summary["seam_temporal_mae"], 20.);
    near(&summary["max_temporal_mae"], 20.);
    assert_eq!(summary["max_temporal_mae_frame"], 9);
    assert_eq!(
        rows[3]["problems"],
        serde_json::json!([[9, "seam_temporal_mae"]])
    );
}

#[test]
fn a_single_bad_frame_fails_each_spatial_gate_even_when_the_mean_passes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    sequences(dir, &[(0, 0), (100, 0), (0, 0)]);
    for (flag, threshold, problem) in [("--max-mae", "50", "mae"), ("--min-ssim", "0.5", "ssim")] {
        let rows = compare(dir, &[flag, threshold], false);
        assert_eq!(rows[3]["problems"], serde_json::json!([[10, problem]]));
    }
}

#[test]
fn temporal_error_uses_visible_rgb_per_pixel_and_channel() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    sequences(dir, &[]);
    let hidden = [255, 85, 212, 0];
    let black = [0, 0, 0, 255];
    let red = [255, 0, 0, 128];
    let green = [0, 255, 0, 128];
    for (name, pixels) in [
        ("preview/shot9.png", [hidden, hidden]),
        ("baseline/ref9.png", [black, black]),
        ("preview/shot10.png", [red, green]),
        ("baseline/ref10.png", [green, red]),
        ("preview/shot11.png", [red, green]),
        ("baseline/ref11.png", [[128, 0, 0, 255], [0, 128, 0, 255]]),
    ] {
        image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(pixels[x as usize]))
            .save(dir.join(name))
            .unwrap();
    }
    let rows = compare(dir, &[], true);
    near(&rows[0]["difference"]["mae"], 0.);
    near(&rows[0]["difference"]["alpha_mae"], 255.);
    near(&rows[2]["difference"]["mae"], 0.);
    near(&rows[2]["difference"]["alpha_mae"], 127.);
    // Swapping the two colors changes four of six channels by 128, even
    // though both frames have identical mean RGB.
    near(&rows[1]["temporal_mae"], 512. / 6.);
    near(&rows[2]["temporal_mae"], 512. / 6.);
}

#[test]
fn reference_requires_identical_indices_and_resolution() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    sequences(dir, &[(1, 1), (2, 2)]);
    let reject = |message: &str| {
        let out = run(dir, &["qa", "preview", "--reference", "baseline"], false);
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(error.contains(message), "{error}");
    };
    let target = dir.join("baseline/ref9.png");
    let shifted = dir.join("baseline/ref11.png");
    fs::rename(&target, &shifted).unwrap();
    reject("sequence frame indices differ");
    fs::remove_file(shifted).unwrap();
    reject("sequence frame indices differ");
    image::RgbaImage::new(1, 2).save(target).unwrap();
    reject("pictures have different dimensions");
}

#[test]
fn a_corrupt_late_reference_preserves_completed_rows_without_a_pass_summary() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    sequences(dir, &[(0, 0), (50, 30), (100, 60)]);
    fs::write(dir.join("baseline/ref11.png"), b"truncated").unwrap();
    let output = run(dir, &["qa", "preview", "--reference", "baseline"], false);
    let rows = lines(&output.stdout);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["frame"], 9);
    assert_eq!(rows[1]["frame"], 10);
    near(&rows[1]["temporal_mae"], 20.);
    assert!(String::from_utf8_lossy(&output.stderr).contains("ref11.png"));
}

#[test]
fn reference_thresholds_require_a_reference_and_finite_values_in_range() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    sequences(dir, &[(0, 0)]);
    let rows = compare(
        dir,
        &["--max-mae=255", "--max-temporal-mae=510", "--min-ssim=-1"],
        true,
    );
    for field in [
        "mean_temporal_mae",
        "max_temporal_mae",
        "max_temporal_mae_frame",
        "seam_temporal_mae",
    ] {
        assert_eq!(rows[1]["comparison"].get(field), Some(&Value::Null));
    }
    for (flag, invalid) in [
        ("--max-mae", ["NaN", "-0.1", "256"]),
        ("--max-temporal-mae", ["inf", "-1", "511"]),
        ("--min-ssim", ["NaN", "-1.1", "1.1"]),
    ] {
        let missing = run(dir, &["qa", "preview", flag, "0"], false);
        assert!(String::from_utf8_lossy(&missing.stderr).contains("--reference"));
        for value in invalid {
            let out = run(
                dir,
                &[
                    "qa",
                    "preview",
                    "--reference",
                    "baseline",
                    &format!("{flag}={value}"),
                ],
                false,
            );
            assert!(
                out.stdout.is_empty(),
                "invalid limit reached frame comparison"
            );
        }
    }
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

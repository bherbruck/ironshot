#![cfg(feature = "cli")]

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn write(root: &Path, name: &str, doc: &Value) {
    fs::write(root.join(name), doc.to_string()).unwrap();
}

fn project(root: &Path, args: &[&str], ok: bool) -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(root)
        .arg("project")
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.success(), ok, "{args:?} {stderr}");
    assert!(!stderr.contains("panicked"), "{args:?} {stderr}");
    output.stdout
}

fn sample(root: &Path, args: &[&str]) -> Value {
    let mut command = vec!["sample", "edit.json", "--clip", "layer", "--json"];
    command.extend_from_slice(args);
    let result: Value = serde_json::from_slice(&project(root, &command, true)).unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["clip"], "layer");
    assert_eq!(result["revision"].as_str().unwrap().len(), 64);
    result
}

// Distinct flat frames make the selected picture observable through the
// native renderer, independently of the sampler's reported ordinal.
fn fixture(root: &Path) -> Value {
    for i in 0..8u8 {
        image::RgbaImage::from_pixel(16, 16, image::Rgba([24 * i, 60, 100, 255]))
            .save(root.join(format!("tile{}.png", 100 + i)))
            .unwrap();
    }
    json!({
        "version":1,"size":[64,32],"rate":"24",
        "media":{"take":{"type":"image_sequence","pattern":"tile%03d.png",
             "frame_origin":100,"count":8,"rate":"24"}},
        "clips":[{"id":"layer","src":"take","at":2,"in":1,"duration":6,"track":0,
           "speed":"1/2","fit":"stretch","audio":false}],
        "events":{"take":[
            {"id":"late","kind":"note","picture":5},
            {"id":"touch","kind":"contact","picture":2,"sub_frame_ppm":250000,
             "tags":["tip","edge"],"world_pos_mm":[-10,0,4],"uv_ppm":[0,1000000],
             "intensity_ppm":600000,"meta":{"part":"A","visible":true}},
            {"id":"snap","kind":"note","picture":2,"sub_frame_ppm":500000,"sample_offset":-5},
            {"id":"early","kind":"contact","picture":0}
        ]}
    })
}

fn column(report: &Value, name: &str) -> Vec<Value> {
    let index = report["columns"]
        .as_array()
        .unwrap()
        .iter()
        .position(|c| c == name)
        .unwrap();
    report["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[index].clone())
        .collect()
}

fn hits(report: &Value, key: &str) -> Vec<Value> {
    report["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| hit[key].clone())
        .collect()
}

#[test]
fn source_time_events_repeat_sort_and_preserve_source_coordinates() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let doc = fixture(dir);
    write(dir, "edit.json", &doc);
    let report = sample(dir, &["--events", "--uv", "0.25", "0.75"]);
    assert_eq!(report["range"], json!([2, 8]));
    assert_eq!(report["step"], 1);
    assert_eq!(
        report["columns"],
        json!([
            "frame",
            "picture",
            "pts_ns",
            "x",
            "y",
            "status",
            "margin_px"
        ])
    );
    assert_eq!(column(&report, "picture"), [1, 1, 2, 2, 3, 3]);
    assert_eq!(
        column(&report, "pts_ns"),
        [
            41_666_666,
            41_666_666,
            83_333_333,
            83_333_333,
            125_000_000,
            125_000_000
        ]
    );
    assert_eq!(report["rows"][2][3].as_f64(), Some(16.));
    assert_eq!(report["rows"][2][4].as_f64(), Some(24.));
    assert_eq!(report["rows"][2][5], "ok");
    assert_eq!(report["uncovered"], json!([]));

    // Offsets override fractional timing. Hits sort by timeline frame, then
    // actual sample, whereas trimmed events are ordered by source position.
    assert_eq!(report["trimmed_out"], json!(["early", "late"]));
    assert_eq!(hits(&report, "id"), ["snap", "touch", "snap", "touch"]);
    assert_eq!(hits(&report, "frame"), [4, 4, 5, 5]);
    assert_eq!(hits(&report, "sample_48k"), [7995, 8500, 9995, 10500]);
    assert_eq!(hits(&report, "occurrence"), [0, 0, 1, 1]);
    assert_eq!(hits(&report, "occurrences"), [2, 2, 2, 2]);
    let hit = &report["events"][1];
    assert_eq!(hit["picture"], 2);
    assert_eq!(hit["source_frame"], 102);
    for key in [
        "kind",
        "sub_frame_ppm",
        "tags",
        "uv_ppm",
        "intensity_ppm",
        "world_pos_mm",
    ] {
        assert_eq!(hit[key], doc["events"]["take"][1][key], "{key}");
    }
}

#[test]
fn picture_filter_only_affects_display_rows_and_event_filters_are_conjunctive() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut doc = fixture(dir);
    let events = doc.as_object_mut().unwrap().remove("events").unwrap();
    doc["media"]["take"]["events"] = events["take"].clone();
    write(dir, "edit.json", &doc);
    let report = sample(
        dir,
        &[
            "--from",
            "f3",
            "--to",
            "8",
            "--step",
            "2",
            "--picture",
            "3",
            "--event-kind",
            "contact",
        ],
    );
    assert_eq!(report["range"], json!([3, 8]));
    assert_eq!(report["step"], 2);
    assert_eq!(column(&report, "frame"), [7]);
    assert_eq!(hits(&report, "id"), ["touch"]);
    assert_eq!(hits(&report, "frame"), [5]);
    assert_eq!(hits(&report, "occurrences"), [1]);
    assert_eq!(report["trimmed_out"], json!(["early"]));
    let empty = sample(
        dir,
        &[
            "--event-kind",
            "contact",
            "--event-id",
            "snap",
            "--picture",
            "7",
        ],
    );
    assert_eq!(empty["events"], json!([]));
    assert_eq!(empty["rows"], json!([]));
    assert_eq!(empty["trimmed_out"], json!([]));
    assert!(empty.get("uncovered").is_none());
}

#[test]
fn reverse_mirrors_subframes_and_a_freeze_repeats_every_occurrence() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut doc = fixture(dir);
    doc["clips"][0]["duration"] = json!(3);
    doc["clips"][0]["in"] = json!(3);
    doc["clips"][0]["speed"] = json!("-1");
    write(dir, "edit.json", &doc);
    let reverse = sample(dir, &["--events"]);
    assert_eq!(column(&reverse, "picture"), [3, 2, 1]);
    // Reverse reflects a quarter-frame event to three quarters, but keeps
    // the explicit -5 sample offset relative to the same output boundary.
    assert_eq!(hits(&reverse, "sample_48k"), [5995, 7500]);

    doc["clips"][0]["in"] = json!(2);
    doc["clips"][0]["speed"] = json!("0");
    write(dir, "edit.json", &doc);
    let held = sample(dir, &["--event-id", "touch"]);
    assert_eq!(column(&held, "picture"), [2, 2, 2]);
    assert_eq!(hits(&held, "sample_48k"), [4500, 6500, 8500]);
    assert_eq!(hits(&held, "occurrence"), [0, 1, 2]);
    assert_eq!(hits(&held, "occurrences"), [3, 3, 3]);
}

#[test]
fn ramp_trim_integrates_the_hidden_prefix_and_skips_events_between_pictures() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut doc = fixture(dir);
    let layer = &mut doc["clips"][0];
    layer.as_object_mut().unwrap().remove("speed");
    layer["duration"] = json!(5);
    layer["ramp"] = json!({"offset":1,"keys":[
        {"at":0,"speed":"1/2","hold":true},
        {"at":2,"speed":"1"},
        {"at":6,"speed":"2"}
    ]});
    write(dir, "edit.json", &doc);
    let result = sample(dir, &["--events"]);
    // The visible positions are 1.5, 2, 3.125, 4.5 and 6.125.
    assert_eq!(column(&result, "picture"), [1, 2, 3, 4, 6]);
    assert_eq!(hits(&result, "sample_48k"), [5995, 6500]);
    assert_eq!(result["trimmed_out"], json!(["early", "late"]));
}

#[test]
fn rational_project_clock_and_picture_clock_match_native_conversion() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut doc = fixture(dir);
    doc["rate"] = json!("30000/1001");
    doc["clips"][0].as_object_mut().unwrap().remove("speed");
    doc["clips"][0]["duration"] = json!(3);
    write(dir, "edit.json", &doc);
    let timed = sample(dir, &["--event-id", "touch"]);
    assert_eq!(column(&timed, "picture"), [0, 1, 2]);
    assert_eq!(hits(&timed, "frame"), [4]);

    doc["clips"][0]["clock"] = json!("pictures");
    write(dir, "edit.json", &doc);
    let pictures = sample(dir, &["--event-id", "touch"]);
    assert_eq!(column(&pictures, "picture"), [1, 2, 3]);
    assert_eq!(
        column(&pictures, "pts_ns"),
        [41_666_666, 83_333_333, 125_000_000]
    );
    // At 30000/1001 frame three spans output samples [4805,6406).
    assert_eq!(hits(&pictures, "frame"), [3]);
    assert_eq!(hits(&pictures, "sample_48k"), [5205]);

    project(dir, &["convert", "edit.json", "-o", "film.json"], true);
    let film: Value = serde_json::from_slice(&fs::read(dir.join("film.json")).unwrap()).unwrap();
    let binding = &film["tracks"][0][0]["event_source"];
    assert_eq!(binding, &json!({"media":"take","clip":"layer"}));
    let source = &film["events"]["take"];
    assert_eq!(source["frame_origin"], 100);
    let touch = source["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "touch")
        .unwrap();
    assert_eq!(touch["meta"], doc["events"]["take"][1]["meta"]);
    project(
        dir,
        &["still", "film.json", "--at", "3", "-o", "sample.png"],
        true,
    );
    let still = image::open(dir.join("sample.png")).unwrap().to_rgba8();
    assert_eq!(still.get_pixel(32, 16).0, [48, 60, 100, 255]);
}

#[test]
fn nested_clip_reports_inactive_ticks_and_projects_child_points_onto_the_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut child = fixture(dir);
    child["size"] = json!([32, 16]);
    child["clips"][0] = json!({"id":"inner","src":"take","at":1,"in":2,"duration":2,
        "track":0,"rect":[4,4,16,8],"fit":"stretch"});
    write(dir, "child.json", &child);
    let parent = json!({
        "version":1,"rate":"48","size":[64,32],
        "media":{"unit":{"type":"comp","path":"child.json"}},
        "clips":[{"id":"layer","src":"unit","at":3,"in":0,"track":0,"duration":6,"fit":"stretch"}]
    });
    write(dir, "edit.json", &parent);
    let result = sample(
        dir,
        &[
            "--inside",
            "inner",
            "--uv",
            "0.25",
            "0.5",
            "--event-id",
            "touch",
        ],
    );
    assert_eq!(result["inside"], "inner");
    assert_eq!(column(&result, "frame"), [3, 4, 5, 6, 7, 8]);
    assert_eq!(column(&result, "comp_frame"), [0, 0, 1, 1, 2, 2]);
    assert_eq!(
        column(&result, "status"),
        ["inactive", "inactive", "ok", "ok", "ok", "ok"]
    );
    for key in ["picture", "pts_ns", "x", "y"] {
        assert!(column(&result, key)[0].is_null(), "{key}");
    }
    for key in ["x", "y"] {
        assert_eq!(column(&result, key)[2].as_f64(), Some(16.));
    }
    assert_eq!(hits(&result, "frame"), [5, 6]);
    assert_eq!(hits(&result, "comp_frame"), [1, 1]);
    assert_eq!(hits(&result, "sample_48k"), [5250, 6250]);
}

#[test]
fn cropped_uv_and_coverage_margin_follow_the_visible_rectangle() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut doc = fixture(dir);
    let layer = &mut doc["clips"][0];
    layer["rect"] = json!([8, 4, 32, 16]);
    layer["fit"] = json!("cover");
    layer["transform"] = json!({"tx":[{"at":0,"value":0},{"at":2,"value":4}]});
    write(dir, "edit.json", &doc);
    let report = sample(dir, &["--uv", "0", "0", "--to", "5", "--step", "2"]);
    assert_eq!(report["uncovered"], json!([2, 4]));
    assert_eq!(column(&report, "status"), ["cropped", "cropped"]);
    // Square plate fitted to a wide rect overflows 8 px at top and bottom.
    for (i, x, margin) in [(0, 8., -24.), (1, 12., -20.)] {
        assert_eq!(column(&report, "x")[i].as_f64(), Some(x));
        assert_eq!(column(&report, "y")[i].as_f64(), Some(-4.));
        assert_eq!(column(&report, "margin_px")[i].as_f64(), Some(margin));
    }
}

#[test]
fn invalid_events_fail_even_when_filtered_or_outside_the_visible_range() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let doc = fixture(dir);
    let reject = |bad: &Value| {
        write(dir, "edit.json", bad);
        project(
            dir,
            &[
                "sample",
                "edit.json",
                "--clip",
                "layer",
                "--event-id",
                "touch",
            ],
            false,
        );
    };
    for (key, value) in [
        ("id", json!("touch")),
        ("kind", json!("")),
        ("picture", json!(8)),
        ("sub_frame_ppm", json!(1_000_000)),
        ("sample_offset", json!(-480_001)),
        ("tags", json!(["a", "a"])),
        ("world_pos_mm", json!([0, 1])),
        ("uv_ppm", json!([0, -1])),
        ("intensity_ppm", json!(1_000_001)),
        ("meta", json!({"nested":{"x":1}})),
        ("unexpected", json!(true)),
    ] {
        let mut bad = doc.clone();
        bad["events"]["take"][0][key] = value;
        reject(&bad);
    }
    let mut duplicate = doc;
    duplicate["media"]["take"]["events"] = json!([]);
    reject(&duplicate);
}

#[test]
fn invalid_sample_requests_fail_instead_of_silently_clamping() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write(dir, "edit.json", &fixture(dir));
    for flags in [
        &["--uv", "0.25", "1.01"][..],
        &["--from", "1"],
        &["--to", "9"],
        &["--from", "5", "--to", "5"],
        &["--step", "0"],
        &["--picture", "8"],
        &["--inside", "inner"],
    ] {
        let mut args = vec!["sample", "edit.json", "--clip", "layer"];
        args.extend_from_slice(flags);
        project(dir, &args, false);
    }
    project(dir, &["sample", "edit.json", "--clip", "missing"], false);
    project(dir, &["sample", "edit.json"], false);
}

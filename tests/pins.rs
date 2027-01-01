#![cfg(feature = "cli")]

use image::RgbaImage;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn run(root: &Path, args: &[&str], success: bool) -> Vec<u8> {
    let out = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(root)
        .arg("project")
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.success(), success, "{args:?} {err}");
    assert!(!err.contains("panicked"), "{err}");
    out.stdout
}

fn write(root: &Path, name: &str, data: &Value) {
    fs::write(root.join(name), data.to_string()).unwrap();
}

fn edit(duration: u32) -> Value {
    json!({
        "version":1,"size":[192,160],"rate":"24",
        "media":{"back":{"type":"solid","color":"#000000"},"ink":{"type":"solid","color":"#FF0000"}},
        "clips":[
          {"id":"back","src":"back","at":0,"in":0,"duration":duration,"track":0},
          {"id":"stamp","src":"ink","at":0,"in":0,"duration":duration,"track":1,
           "rect":[4,8,16,16],"pin":{"path":"data.track","rate":"12","loss":"hold"}}
        ]
    })
}

fn plane() -> Value {
    json!({
        "version":1,"width":192,"height":160,"model":"translation",
        "from":0,"to":3,"reference":0,"roi":{"x":4,"y":8,"w":16,"h":16},
        "frames":[
           {"frame":0,"status":"tracked","matches":4,"inliers":4,"confidence":1,
            "motion":[[1,0,0],[0,1,0],[0,0,1]],"center":{"x":12,"y":16},"rms_px":0},
           {"frame":1,"status":"tracked","matches":4,"inliers":4,"confidence":1,
            "motion":[[1,0,40],[0,1,0],[0,0,1]],"center":{"x":52,"y":16},"rms_px":0},
           {"frame":2,"status":"lost","reason":"no_features","matches":0,"inliers":0,
            "confidence":0,"motion":null,"center":null,"rms_px":null}
        ]
    })
}

fn surface() -> Value {
    let points = json!([[4, 8], [20, 8], [4, 24], [20, 24]]);
    json!({
        "version":1,"width":192,"height":160,"model":"surface",
        "from":0,"to":2,"reference_frame":0,
        "grid":{"cols":2,"rows":2,"coordinates":"pixel_centers_0_based",
                "order":"row_major_top_down","diagonal":"tl_br","reference":points},
        "frames":[
           {"frame":0,"status":"reference","reason":null,"matches":4,"inliers":4,
            "support":1,"confidence":[1,1,1,1],"min_area_ratio":1,"vertices":points},
           {"frame":1,"status":"tracked","reason":null,"matches":4,"inliers":4,
            "support":1,"confidence":[1,1,1,1],"min_area_ratio":0.5,
            "vertices":[[44,8],[68,8],[44,24],[52,24]]}
        ]
    })
}

fn sample(root: &Path) -> Value {
    let out = run(root, &["sample", "edit.json", "--clip", "stamp"], true);
    let mut result: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        result["columns"],
        json!(["frame", "track_frame", "confidence", "x", "y", "status"])
    );
    result["rows"].take()
}

fn still(root: &Path, file: &str, frame: usize) -> RgbaImage {
    run(
        root,
        &["still", file, "--at", &frame.to_string(), "-o", "out.png"],
        true,
    );
    image::open(root.join("out.png")).unwrap().to_rgba8()
}

#[test]
fn interpolated_plate_pixels_match_sample_and_loss_policy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut doc = edit(6);
    write(root, "data.track", &plane());
    write(root, "edit.json", &doc);
    let rows = sample(root);
    assert_eq!(rows[1][1], "1/2");
    assert_eq!(rows[4][5], "held");
    for (f, x) in [(0, 12u32), (1, 32), (2, 52), (3, 52), (4, 52), (5, 52)] {
        assert_eq!(rows[f][3].as_f64(), Some(f64::from(x)));
        let img = still(root, "edit.json", f);
        for (i, j, pixel) in img.enumerate_pixels() {
            let inside = (x - 8..x + 8).contains(&i) && (8..24).contains(&j);
            assert_eq!(pixel[0] > 127, inside, "frame {f}, pixel {i},{j}");
        }
    }
    doc["clips"][1]["pin"]["loss"] = json!("hide");
    write(root, "edit.json", &doc);
    let rows = sample(root);
    assert!(rows[4][3].is_null());
    assert_eq!(rows[4][5], "no_features");
    assert!(still(root, "edit.json", 4).pixels().all(|p| p[0] == 0));
    doc["clips"][1]["pin"]["loss"] = json!("error");
    write(root, "edit.json", &doc);
    run(root, &["validate", "edit.json"], false);
}

#[test]
fn custom_corners_follow_the_track_outside_the_reference_roi() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut doc = edit(6);
    doc["clips"][1]["pin"]["surface"] = json!({"corners":[[60,8],[96,8],[88,32],[68,32]]});
    write(root, "data.track", &plane());
    write(root, "edit.json", &doc);

    // Halfway to the second observation, the trapezoid has moved 20 px.
    // Its diagonals intersect 36 / (36 + 20) of the way down the stamp.
    let rows = sample(root);
    assert_eq!(rows[1][3].as_f64(), Some(98.0));
    let center_y = 8.0 + 24.0 * 36.0 / 56.0;
    assert!((rows[1][4].as_f64().unwrap() - center_y).abs() < 1e-5);
    let img = still(root, "edit.json", 1);
    assert_eq!(img.get_pixel(32, 16)[0], 0);
    assert!(img.get_pixel(83, 10)[0] > 240);
    assert_eq!(img.get_pixel(83, 30)[0], 0);
    assert!(img.get_pixel(98, 30)[0] > 240);
}

#[test]
fn effect_order_selects_source_or_destination_space() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "data.track", &plane());
    let mut doc = edit(6);
    doc["clips"][1]["effects"] = json!([{"type":"frame","rect":[4,8,8,16]}]);
    doc["clips"][1]["pin"]["after_effects"] = json!(1);
    write(root, "edit.json", &doc);
    // Crop the left half before moving it 40 pixels to the right.
    let left = still(root, "edit.json", 2);
    assert!(left.get_pixel(48, 16)[0] > 240);
    assert_eq!(left.get_pixel(56, 16)[0], 0);

    // In canvas space the very same mask misses the moved stamp.
    doc["clips"][1]["pin"]["after_effects"] = json!(0);
    write(root, "edit.json", &doc);
    assert!(still(root, "edit.json", 2).pixels().all(|p| p[0] == 0));
}

#[test]
fn surface_projected_center_and_package_survive_removing_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut doc = edit(4);
    write(root, "data.track", &surface());
    write(root, "edit.json", &doc);
    let rows = sample(root);
    assert_eq!(rows[2][3].as_f64(), Some(50.5));
    assert_eq!(rows[2][4].as_f64(), Some(20.5));
    let full = still(root, "edit.json", 2);
    // The top edge spans 24 pixels and the lower edge only eight.
    assert!(full.get_pixel(62, 10)[0] > 240);
    assert_eq!(full.get_pixel(62, 22)[0], 0);

    // Isolate a 4x4 fiducial at UV (0.5,0.5). Its projection should follow
    // the grid even though the projected center is off the bounding-box center.
    doc["clips"][1]["effects"] = json!([{"type":"frame","rect":[10,14,4,4]}]);
    write(root, "edit.json", &doc);
    let marked = still(root, "edit.json", 2);
    assert!(marked.get_pixel(50, 20)[0] > 240);
    assert_eq!(marked.get_pixel(56, 16)[0], 0);
    run(root, &["package", "edit.json", "-o", "packed"], true);
    fs::remove_file(root.join("data.track")).unwrap();
    fs::remove_file(root.join("edit.json")).unwrap();
    run(root, &["verify-package", "packed"], true);
    assert_eq!(marked, still(root, "packed/film.json", 2));
}

#[test]
fn corrupt_motion_and_surface_data_fail_at_validation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "edit.json", &edit(4));
    for (mut track, pointer, value) in [
        (plane(), "/frames/1/center/x", json!(12)),
        (plane(), "/frames/1/motion/0/0", json!(0)),
        (plane(), "/frames/1/frame", json!(7)),
        (surface(), "/frames/1/vertices/3", json!([42, 15])),
        (surface(), "/grid/diagonal", json!("unknown")),
    ] {
        *track.pointer_mut(pointer).unwrap() = value;
        write(root, "data.track", &track);
        run(root, &["validate", "edit.json"], false);
    }
}

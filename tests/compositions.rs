#![cfg(feature = "cli")]
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(root: &Path, args: &[&str], ok: bool) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        ok,
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}
fn save(root: &Path, name: &str, doc: &Value) {
    fs::write(root.join(name), doc.to_string()).unwrap();
}
fn frame(root: &Path, file: &str, at: u32) -> image::RgbaImage {
    run(
        root,
        &[
            "project",
            "still",
            file,
            "--at",
            &at.to_string(),
            "-o",
            "sample.png",
        ],
        true,
    );
    image::open(root.join("sample.png")).unwrap().to_rgba8()
}
fn child() -> Value {
    json!({"version":1,"rate":"24000/1001","size":[16,16],
 "media":{"logo":{"type":"image_sequence","files":["red.png","blue.png","green.png"],"rate":"24000/1001"}},
 "clips":[{"id":"logo","src":"logo","at":0,"in":0,"duration":3,"track":0,"fit":"stretch","rect":[4,4,8,8]}]})
}
fn parent() -> Value {
    json!({"version":1,"rate":"30000/1001","size":[32,16],
 "media":{"unit":{"type":"comp","path":"assets/unit.json"},"base":{"type":"solid","color":"#FFFFFF"}},
 "clips":[{"id":"back","src":"base","track":0,"at":0,"duration":12,"in":0},
 {"id":"ahead","src":"unit","at":1,"in":0,"duration":4,"track":1},
 {"id":"backwards","src":"unit","at":5,"in":3,"duration":4,"speed":"-1","audio":false,"track":1},
 {"id":"still","src":"unit","at":9,"in":2,"duration":3,"speed":"0","audio":false,"track":1}]})
}
const R: [u8; 4] = [255, 0, 0, 255];
const G: [u8; 4] = [0, 255, 0, 255];
const B: [u8; 4] = [0, 0, 255, 255];
fn fixture(root: &Path) {
    fs::create_dir(root.join("assets")).unwrap();
    for (name, color) in [("red", R), ("green", G), ("blue", B)] {
        image::RgbaImage::from_pixel(4, 4, image::Rgba(color))
            .save(root.join(format!("assets/{name}.png")))
            .unwrap();
    }
    save(root, "assets/unit.json", &child());
    save(root, "master.json", &parent());
}

#[test]
fn rational_child_clock_reverses_and_freezes_across_cuts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let mut doc = parent();
    doc["shutter_deg"] = json!(360);
    doc["shutter_samples"] = json!(4);
    save(root, "master.json", &doc);
    let expected = [[255; 4], R, R, B, G, G, B, R, R, B, B, B];
    run(
        root,
        &["project", "render", "master.json", "-o", "frames"],
        true,
    );
    for (i, color) in expected.iter().enumerate() {
        let img = image::open(root.join(format!("frames/f{i:06}.png")))
            .unwrap()
            .to_rgba8();
        assert_eq!(&img.get_pixel(16, 8).0, color, "frame {i}");
        assert_eq!(img.get_pixel(10, 8).0, [255; 4]);
    }
    let img = frame(root, "master.json", 6);
    assert_eq!(img.get_pixel(16, 8).0, B);
    let output = run(
        root,
        &["project", "inspect", "master.json", "--at", "6"],
        true,
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["active"][1]["comp_frame"], 1);
    assert_eq!(
        report["active"][1]["comp_layers"].as_array().unwrap().len(),
        1
    );
}
#[test]
fn held_transforms_switch_on_the_authored_child_and_parent_frames() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // At 24 fps neither frame 1 nor frame 2 starts on a whole nanosecond.
    let mut tile = json!({
        "version":1, "rate":"24", "size":[32,16],
        "media":{"ink":{"type":"solid","color":"#FFFFFF80"}},
        "clips":[{"id":"ink","src":"ink","track":0,"at":0,"in":0,"duration":4,
            "rect":[2,2,8,8],
            "transform":{"tx":[{"at":0,"value":0,"ease":"hold"},{"at":1,"value":20}]}}]
    });
    let mut edit = json!({
        "version":1, "rate":"24", "size":[32,32],
        "media":{"tile":{"type":"comp","path":"tile.json"}},
        "clips":[{"id":"tile","src":"tile","track":0,"at":0,"in":0,"duration":4,
            "rect":[0,0,32,16],
            "transform":{"ty":[{"at":0,"value":0,"ease":"hold"},{"at":2,"value":16}]}}]
    });
    let coverage = |index| {
        let image = frame(root, "master.json", index);
        [(5, 5), (25, 5), (25, 21)].map(|(x, y)| image.get_pixel(x, y)[3])
    };
    save(root, "tile.json", &tile);
    save(root, "master.json", &edit);
    assert_eq!(coverage(0), [128, 0, 0]);
    assert_eq!(coverage(1), [0, 128, 0]);
    assert_eq!(coverage(2), [0, 0, 128]);

    // Each shutter straddles its own cut. Only the early tap sees the
    // previous position. The center and late taps see the new position.
    for doc in [&mut tile, &mut edit] {
        doc["shutter_deg"] = json!(360);
        doc["shutter_samples"] = json!(3);
    }
    save(root, "tile.json", &tile);
    save(root, "master.json", &edit);
    assert_eq!(coverage(1), [43, 85, 0]);
    assert_eq!(coverage(2), [0, 43, 85]);
}

#[test]
fn conversion_and_packaging_embed_child_and_rebase_its_local_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    run(
        root,
        &[
            "project",
            "convert",
            "master.json",
            "-o",
            "elsewhere/film.json",
        ],
        true,
    );
    run(
        root,
        &["project", "package", "master.json", "-o", "bundle"],
        true,
    );
    fs::remove_file(root.join("assets/unit.json")).unwrap();
    assert_eq!(frame(root, "elsewhere/film.json", 4).get_pixel(16, 8).0, G);
    fs::rename(root.join("assets"), root.join("gone")).unwrap();
    run(root, &["project", "verify-package", "bundle"], true);
    assert_eq!(frame(root, "bundle/film.json", 4).get_pixel(16, 8).0, G);
    let file = fs::read_dir(root.join("bundle/assets"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(file, b"invalid").unwrap();
    run(root, &["project", "verify-package", "bundle"], false);
}
#[test]
fn child_transforms_effects_and_blend_apply_before_flattening() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let mut doc = parent();
    doc["media"]["base"]["color"] = json!("#00FFFF");
    let front = &mut doc["clips"][1];
    front["effects"] = json!([{"type":"invert"}]);
    front["transform"] = json!({"tx":4});
    front["blend"] = json!("difference");
    save(root, "master.json", &doc);
    let img = frame(root, "master.json", 1);
    assert_eq!(img.get_pixel(13, 8).0, [0, 255, 255, 255]);
    assert_eq!(img.get_pixel(21, 8).0, [0, 0, 0, 255]);
}
#[test]
fn live_children_invalidate_frame_cache_and_enforce_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let render = [
        "--project",
        "master.json",
        "--resume",
        "--at",
        "1",
        "--limit",
        "1",
        "-o",
        "frames",
    ];
    run(root, &render, true);
    let mut c = child();
    c["clips"][0]["opacity"] = json!(0.5);
    save(root, "assets/unit.json", &c);
    run(root, &render, false);
    let mut doc = parent();
    doc["clips"][1]["in"] = json!(1);
    save(root, "long.json", &doc);
    run(root, &["project", "validate", "long.json"], false);
    c["media"]["loop"] = json!({"type":"comp","path":"unit.json"});
    save(root, "assets/unit.json", &c);
    run(root, &["project", "validate", "master.json"], false);
    run(
        root,
        &["project", "package", "master.json", "-o", "nested"],
        false,
    );
}

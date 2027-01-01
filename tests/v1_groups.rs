#![cfg(feature = "cli")]
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn project(dir: &Path, args: &[&str], ok: bool) -> Vec<u8> {
    let result = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .arg("project")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        ok,
        "{args:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}
fn save(dir: &Path, doc: &Value) {
    fs::write(dir.join("test.json"), doc.to_string()).unwrap();
}
fn sample(dir: &Path, name: &str, frame: u32) -> image::RgbaImage {
    project(
        dir,
        &["still", name, "--at", &frame.to_string(), "-o", "frame.png"],
        true,
    );
    image::open(dir.join("frame.png")).unwrap().to_rgba8()
}

fn scene() -> Value {
    json!({"version":1,"size":[32,16],"rate":"24",
    "media":{"red":{"type":"solid","color":"#FF0000"},"green":{"type":"solid","color":"#00FF00"},"blue":{"type":"solid","color":"#0000FF"}},
    "clips":[
       {"id":"b","src":"blue","track":0,"at":0,"in":0,"duration":6},
       {"id":"r","src":"red","track":1,"at":1,"in":0,"duration":4,"rect":[2,2,8,8]},
       {"id":"g","src":"green","track":2,"at":2,"in":0,"duration":2,"rect":[6,2,8,8]}
    ]})
}
#[test]
fn isolate_once_then_position_at_absolute_frame_and_undo() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let doc = scene();
    save(dir, &doc);
    let ops = json!([
        {"op":"group","id":"stack","group":{"isolate":true,"transform":{"opacity":0.5},"parent":"drift"}},
        {"op":"group","id":"drift","group":{"transform":{"tx":[{"at":0,"value":0},{"at":4,"value":8}]}}},
        {"op":"group","id":"nested","group":{"parent":"stack","transform":{"ty":2}}},
        {"op":"set","id":"r","fields":{"parent":"nested"}},
        {"op":"set","id":"g","fields":{"parent":"nested"}}
    ]);
    let receipt = project(
        dir,
        &[
            "apply",
            "test.json",
            "--ops",
            &ops.to_string(),
            "--with-undo",
            "-o",
            "layers.json",
        ],
        true,
    );
    let image = sample(dir, "layers.json", 2);
    assert_eq!(image.get_pixel(7, 5).0, [188, 0, 188, 255]);
    assert_eq!(image.get_pixel(12, 5).0, [0, 188, 188, 255]);
    assert_eq!(image.get_pixel(7, 3).0, [0, 0, 255, 255]);
    fs::write(dir.join("receipt.json"), receipt).unwrap();
    project(
        dir,
        &[
            "apply",
            "layers.json",
            "--ops",
            "receipt.json",
            "-o",
            "restored.json",
        ],
        true,
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(dir.join("restored.json")).unwrap()).unwrap(),
        doc
    );
}

#[test]
fn hidden_shared_mask_applies_linear_luma_before_inversion() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut doc = scene();
    doc["clips"][1]["matte"] = json!({"clip":"g","mode":"luma"});
    save(dir, &doc);
    let image = sample(dir, "test.json", 2);
    let [r, g, b, a] = image.get_pixel(8, 5).0;
    assert!(
        r.abs_diff(220) <= 1 && g == 0 && b.abs_diff(146) <= 1 && a == 255,
        "{r} {g} {b} {a}"
    );
    assert_eq!(image.get_pixel(4, 5).0, [0, 0, 255, 255]);
    assert_eq!(image.get_pixel(12, 5).0, [0, 0, 255, 255]);
    doc["clips"][1]["matte"] = json!({"clip":"g","invert":true});
    doc["clips"][0]["matte"] = json!({"clip":"g"});
    save(dir, &doc);
    project(dir, &["convert", "test.json", "-o", "film.json"], true);
    let image = sample(dir, "film.json", 1);
    assert_eq!(image.get_pixel(4, 5).0, [255, 0, 0, 255]);
    assert_eq!(image.get_pixel(12, 5)[3], 0);
    let image = sample(dir, "film.json", 2);
    assert_eq!(image.get_pixel(4, 5).0, [255, 0, 0, 255]);
    assert_eq!(image.get_pixel(8, 5).0, [0, 0, 255, 255]);
}
#[test]
fn invalid_hierarchies_and_matte_cycles_fail_at_load() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for i in 0..6 {
        let mut doc = scene();
        doc["groups"] = json!({"iso":{"isolate":true},"inner":{"parent":"iso"}});
        doc["clips"][0]["parent"] = json!("iso");
        match i {
            0 => doc["groups"]["iso"]["parent"] = json!("inner"),
            1 => doc["clips"][2]["parent"] = json!("inner"),
            2 => doc["groups"]["inner"]["isolate"] = json!(true),
            3 => doc["clips"][1]["matte"] = json!({"clip":"b"}),
            4 => doc["clips"][1]["matte"] = json!({"clip":"r"}),
            _ => doc["clips"][1]["matte"] = json!({"clip":"missing"}),
        }
        save(dir, &doc);
        project(dir, &["validate", "test.json"], false);
    }
}

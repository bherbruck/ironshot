#![cfg(feature = "cli")]

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn footage(dir: &Path) -> Value {
    for i in 0..10u8 {
        image::RgbaImage::from_pixel(16, 16, image::Rgba([20 * i, 24, 140, 255]))
            .save(dir.join(format!("frame{i:03}.png")))
            .unwrap();
    }
    json!({
        "version":1,"size":[16,16],"rate":"30000/1001",
        "media":{"shot":{"type":"image_sequence","pattern":"frame%03d.png",
            "frame_origin":0,"count":10,"rate":"30000/1001"}},
        "clips":[{"id":"a","src":"shot","at":0,"track":0,"in":1,"duration":5,
            "audio":false,"ramp":{"offset":1,"keys":[
                {"at":0,"speed":"1/2","hold":true},
                {"at":2,"speed":"1"},{"at":6,"speed":"3"}
            ]}}]
    })
}

fn run(dir: &Path, args: &[&str], ok: bool) {
    let out = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .arg("project")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn trimmed_ramp_survives_conversion_and_out_of_order_seeks() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let doc = footage(dir);
    fs::write(dir.join("shot.json"), doc.to_string()).unwrap();
    run(dir, &["convert", "shot.json", "-o", "film.json"], true);
    // The visible source positions are 1.5, 2, 3.25, 5 and 7.25.
    for (doc, frame, index) in [
        ("film.json", 4, 7),
        ("film.json", 0, 1),
        ("shot.json", 2, 3),
        ("film.json", 1, 2),
        ("shot.json", 3, 5),
    ] {
        let output = format!("still{frame}.png");
        run(
            dir,
            &["still", doc, "--at", &format!("f{frame}"), "-o", &output],
            true,
        );
        let image = image::open(dir.join(output)).unwrap().to_rgba8();
        assert_eq!(image.get_pixel(4, 4).0, [20 * index, 24, 140, 255]);
    }
}

#[test]
fn reject_conflicting_clocks_and_trims_that_hide_invalid_tails() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let doc = footage(dir);
    for field in ["speed", "clock", "audio", "duration", "rate", "count"] {
        let mut invalid = doc.clone();
        match field {
            "speed" => invalid["clips"][0]["speed"] = json!("1"),
            "clock" => invalid["clips"][0]["clock"] = json!("pictures"),
            "audio" => {
                invalid["clips"][0].as_object_mut().unwrap().remove("audio");
            }
            "duration" => invalid["clips"][0]["duration"] = json!(6),
            "rate" => invalid["media"]["shot"]["rate"] = json!("24"),
            _ => {
                invalid["clips"][0]["duration"] = json!(1);
                invalid["media"]["shot"]["count"] = json!(9);
            }
        }
        let name = format!("{field}.json");
        fs::write(dir.join(&name), invalid.to_string()).unwrap();
        run(dir, &["validate", &name], false);
    }
}

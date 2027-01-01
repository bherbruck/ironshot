#![cfg(feature = "cli")]

use ironshot::post::Lut;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const SWAP: &str = "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 0 1\n1 0 1\n0 1 0\n1 1 0\n0 1 1\n1 1 1\n";

fn fixture() -> Value {
    json!({
        "version":1,"size":[32,16],"rate":"24",
        "media":{
            "back":{"type":"solid","color":"#FF0000"},
            "front":{"type":"solid","color":"#0000FF"},
            "look":"swap.cube"
        },
        "clips":[
            {"id":"a","src":"back","track":0,"at":0,"in":0,"duration":3},
            {"id":"b","src":"front","track":1,"at":0,"in":0,"duration":3,
             "rect":[8,0,16,16],"effects":[
                 {"type":"lut","src":"look","space":"srgb",
                  "strength":[{"at":0,"value":0},{"at":2,"value":1}]},
                 {"type":"light_wrap","radius":3,"edge_width":3,"strength":1}
            ]}
        ]
    })
}

fn project(dir: &Path, args: &[&str], success: bool) {
    let output = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .arg("project")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn animated_cube_and_light_wrap_match_bloodshot() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("swap.cube"), SWAP).unwrap();
    fs::write(dir.path().join("clip.json"), fixture().to_string()).unwrap();
    project(dir.path(), &["validate", "clip.json"], true);

    // Reference strips measured from Bloodshot's Linux project still output.
    // The LUT swaps blue and green in sRGB and the red backdrop wraps last.
    for (i, [green, blue]) in [[0, 255], [128, 128], [255, 0]].into_iter().enumerate() {
        let path = format!("{i}.png");
        project(
            dir.path(),
            &["still", "clip.json", "--at", &i.to_string(), "-o", &path],
            true,
        );
        let image = image::open(dir.path().join(path)).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (32, 16));
        for (x, y, pixel) in image.enumerate_pixels() {
            let expected = match x.min(31 - x) {
                0..8 => [255, 0, 0, 255],
                8 => [227, green, blue, 255],
                9 => [160, green, blue, 255],
                10 => [84, green, blue, 255],
                _ => [0, green, blue, 255],
            };
            assert!(
                pixel
                    .0
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) <= 1),
                "frame {i} at ({x}, {y}) expected {expected:?}, got {pixel:?}"
            );
        }
    }
}

#[test]
fn unknown_media_and_non_project_tables_fail_validation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip.json");
    let mut doc = fixture();
    fs::write(&path, doc.to_string()).unwrap();
    let cube = dir.path().join("swap.cube");
    for invalid in [
        "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n".to_owned(),
        format!("DOMAIN_MIN -65505 0 0\n{SWAP}"),
        format!("DOMAIN_MAX 0.00000001 1 1\n{SWAP}"),
        SWAP.replace("1 1 1", "1 1 65505"),
    ] {
        let lut = Lut::parse(&invalid).unwrap();
        assert!(!lut.valid_project_cube());
        fs::write(&cube, invalid).unwrap();
        project(dir.path(), &["validate", "clip.json"], false);
    }
    fs::write(cube, SWAP).unwrap();
    doc["clips"][1]["effects"][0]["src"] = json!("front");
    fs::write(path, doc.to_string()).unwrap();
    project(dir.path(), &["validate", "clip.json"], false);
}

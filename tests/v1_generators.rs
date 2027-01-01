#![cfg(feature = "cli")]

use serde_json::{Value, json};
use std::{fs, process::Command};

fn project(media: Value) -> Value {
    json!({
        "version":1,"rate":"24","size":[64,32],
        "media":{"base":{"type":"solid","color":"#000000"},"graphic":media},
        "clips":[
            {"id":"a","src":"base","track":0,"at":0,"in":0,"duration":12},
            {"id":"b","src":"graphic","track":1,"at":0,"in":0,"duration":12}
        ]
    })
}

fn still(doc: Value, frame: u32) -> image::RgbaImage {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("scene.json"), doc.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(temp.path())
        .args([
            "project",
            "still",
            "scene.json",
            "--at",
            &frame.to_string(),
            "-o",
            "frame.png",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    image::open(temp.path().join("frame.png"))
        .unwrap()
        .to_rgba8()
}

#[test]
fn diagonal_gradient_projects_in_physical_pixels_and_premultiplies_alpha() {
    let scene = project(json!({"type":"gradient","from":"#ff000000","to":"#0000ff","angle":45}));
    let img = still(scene, 0);
    assert_eq!(img.get_pixel(15, 16), img.get_pixel(30, 1));
    let [r, g, b, a] = img.get_pixel(39, 8).0;
    assert_eq!([r, g, a], [0, 0, 255]);
    assert!((186..=189).contains(&b));
}

#[test]
fn rounded_solid_clamps_radius_to_half_the_short_side() {
    let mut scene = project(json!({"type":"solid","radius":500,"color":"#00ff00"}));
    scene["clips"][1]["rect"] = json!([16, 0, 32, 32]);
    let img = still(scene, 0);
    assert_eq!(img.get_pixel(17, 1).0, [0, 0, 0, 255]);
    assert_eq!(img.get_pixel(32, 1).0, [0, 255, 0, 255]);
}

#[test]
fn centered_viewbox_respects_winding_and_keeps_stroke_bleed() {
    let mut scene = project(
        json!({"type":"path","viewbox":[32,32],"fill":"#ff0000","stroke":"#00ff00","stroke_width":6,
        "commands":[["M",0,0],["L",32,0],["L",32,32],["L",0,32],["Z"],
            ["M",8,8],["L",8,24],["L",24,24],["L",24,8],["Z"]]}),
    );
    scene["clips"][1]["rect"] = json!([16, 0, 32, 32]);
    let img = still(scene, 0);
    assert_eq!(img.get_pixel(14, 16).0, [0, 255, 0, 255]);
    assert_eq!(img.get_pixel(20, 16).0, [255, 0, 0, 255]);
    assert_eq!(img.get_pixel(32, 16).0, [0, 0, 0, 255]);
}

#[test]
fn moving_polygon_samples_source_frames_and_holds_its_last_pose() {
    let mut scene = project(
        json!({"type":"path","viewbox":[64,32],"fill":"#ffffff","commands":[
            {"at":0,"value":[["M",0,4],["L",12,4],["L",12,28],["L",0,28],["Z"]]},
            {"at":8,"value":[["M",48,4],["L",60,4],["L",60,28],["L",48,28],["Z"]]}
        ]}),
    );
    scene["clips"][1]["in"] = json!(3);
    let middle = still(scene.clone(), 1);
    assert_eq!(middle.get_pixel(30, 16).0, [255; 4]);
    assert_eq!(middle.get_pixel(7, 16).0, [0, 0, 0, 255]);
    let end = still(scene, 9);
    assert_eq!(end.get_pixel(54, 16).0, [255; 4]);
}

#[test]
fn moving_reversed_trim_follows_one_tape_across_contours() {
    let scene = project(
        json!({"type":"path","viewbox":[64,32],"stroke":"#ffffff","stroke_width":4,
            "commands":[["M",0,8],["L",64,8],["M",0,24],["C",12,24,48,24,64,24]],
            "trim_start":[{"at":0,"value":100},{"at":8,"value":50}],"trim_end":25
        }),
    );
    let img = still(scene, 4);
    for (x, y, lit) in [
        (8, 8, false),
        (48, 8, true),
        (8, 24, true),
        (48, 24, false),
        (32, 16, false),
    ] {
        assert_eq!(img.get_pixel(x, y).0[0], if lit { 255 } else { 0 });
    }
}

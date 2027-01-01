#![cfg(feature = "cli")]

use image::{Rgba, RgbaImage};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn project(source: Value) -> Value {
    json!({
        "version":1,"size":[32,16],"rate":"24/1",
        "media":{"black":{"type":"solid","color":"#000000"},"ink":source},
        "clips":[
            {"id":"paper","src":"black","at":0,"in":0,"duration":7,"track":0},
            {"id":"stamp","src":"ink","at":2,"in":0,"duration":5,"track":1,"rect":[4,4,8,4]}
        ]
    })
}

fn cli(dir: &Path, args: &[&str], ok: bool) {
    let result = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        ok,
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn render(dir: &Path, source: &str, frame: u32, options: &[&str]) -> RgbaImage {
    let at = frame.to_string();
    let path = format!("frame-{frame}.png");
    let mut args = vec!["--project", source, "--at", &at, "-o", &path];
    args.extend_from_slice(options);
    cli(dir, &args, true);
    image::open(dir.join(path)).unwrap().to_rgba8()
}

#[test]
fn a_frame_mask_moves_with_the_transformed_layer() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut film = project(json!({"type":"solid","color":"#FF0000"}));
    let clip = &mut film["clips"][1];
    clip["transform"] = json!({"tx":12});
    clip["effects"] = json!([{"type":"frame","rect":[4,4,4,4]}]);
    fs::write(dir.join("move.json"), film.to_string()).unwrap();
    let img = render(dir, "move.json", 2, &[]);
    assert_eq!(img.get_pixel(6, 6).0, [0, 0, 0, 255]);
    assert_eq!(img.get_pixel(18, 6).0, [255, 0, 0, 255]);
    assert_eq!(img.get_pixel(22, 6).0, [0, 0, 0, 255]);
}

#[test]
fn motion_applies_after_rect_and_opacity_multiplies_in_linear_light() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut doc = project(json!({"type":"solid","color":"#FF0000"}));
    let clip = &mut doc["clips"][1];
    clip["opacity"] = json!(0.5);
    clip["transform"] = json!({
        "rotation":90,
        "tx":[{"at":0,"value":0,"ease":"smooth"},{"at":4,"value":8}],
        "opacity":[{"at":0,"value":0},{"at":4,"value":1}]
    });
    fs::write(dir.join("edit.json"), doc.to_string()).unwrap();
    // On local frame two the 8x4 rect rotates around (8,6) and moves
    // right by four. The rotated mark extends beyond its original rect.
    for (scale, args) in [(1, &[][..]), (2, &["--width", "64", "--height", "32"][..])] {
        let img = render(dir, "edit.json", 4, args);
        assert_eq!(img.dimensions(), (32 * scale, 16 * scale));
        for (x, y, p) in img.enumerate_pixels() {
            let ink = (10 * scale..14 * scale).contains(&x) && (2 * scale..10 * scale).contains(&y);
            let red = if ink { 137 } else { 0 };
            assert!(p[0].abs_diff(red) <= 1, "unexpected pixel {p:?} at {x},{y}");
            assert_eq!(&p.0[1..], &[0, 0, 255]);
        }
    }
    let start = render(dir, "edit.json", 2, &[]);
    assert!(start.pixels().all(|p| p.0 == [0, 0, 0, 255]));
}

#[test]
fn cover_pans_a_frozen_source_behind_the_translated_crop_and_survives_conversion() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let colors = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    RgbaImage::from_fn(12, 4, |x, _| Rgba(colors[x as usize / 4]))
        .save(dir.join("bars.png"))
        .unwrap();
    let mut doc = project(json!({"type":"image_sequence","files":["bars.png"],"rate":"24/1"}));
    let clip = &mut doc["clips"][1];
    clip["rect"] = json!([8, 2, 12, 12]);
    clip["speed"] = json!("0");
    clip["audio"] = json!(false);
    clip["fit"] = json!("cover");
    clip["fit_align"] = json!([[{"at":0,"value":0},{"at":4,"value":1}],0.5]);
    clip["transform"] = json!({"tx":4});
    fs::write(dir.join("edit.json"), doc.to_string()).unwrap();
    cli(
        dir,
        &["project", "convert", "edit.json", "-o", "film.json"],
        true,
    );
    for (i, expected) in colors.into_iter().enumerate() {
        let frame = 2 + 2 * i as u32;
        let img = render(dir, "edit.json", frame, &[]);
        assert_eq!(img.get_pixel(18, 8).0, expected);
        for x in [11, 24] {
            assert_eq!(img.get_pixel(x, 8).0, [0, 0, 0, 255]);
        }
        assert_eq!(img, render(dir, "film.json", frame, &[]));
    }
}

#[test]
fn contain_aligns_the_image_without_moving_the_rect() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    RgbaImage::from_pixel(4, 4, Rgba([255; 4]))
        .save(dir.join("square.png"))
        .unwrap();
    let mut doc = project(json!("square.png"));
    doc["clips"][1]["fit_align"] = json!([1, 0]);
    fs::write(dir.join("edit.json"), doc.to_string()).unwrap();
    let img = render(dir, "edit.json", 2, &[]);
    assert_eq!(img.get_pixel(7, 5).0, [0, 0, 0, 255]);
    assert_eq!(img.get_pixel(8, 5).0, [255; 4]);
    assert_eq!(img.get_pixel(11, 5).0, [255; 4]);
    assert_eq!(img.get_pixel(12, 5).0, [0, 0, 0, 255]);
}

#[test]
fn invalid_controls_fail_even_when_seeking_outside_the_clip() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    RgbaImage::from_pixel(4, 4, Rgba([255; 4]))
        .save(dir.join("square.png"))
        .unwrap();
    for (field, bad) in [
        ("fit_align", json!([[{"at":0,"value":0}],0.5])),
        ("fit_align", json!([2, 0.5])),
        ("transform", json!({"angle":1})),
        (
            "transform",
            json!({"ty":[{"at":1,"value":0},{"at":-1,"value":1}]}),
        ),
        (
            "transform",
            json!({"opacity":[{"at":0,"value":0,"ease":"bezier"}]}),
        ),
    ] {
        let mut doc = project(json!("square.png"));
        doc["clips"][1][field] = bad;
        fs::write(dir.join("edit.json"), doc.to_string()).unwrap();
        cli(
            dir,
            &["--project", "edit.json", "--at", "0", "-o", "bad.png"],
            false,
        );
        assert!(!dir.join("bad.png").exists());
    }
}

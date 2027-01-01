#![cfg(feature = "cli")]

use image::RgbaImage;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

fn card(text: Value) -> Value {
    json!({"version":1,"size":[320,160],"rate":"24",
        "media":{"title":text},
        "clips":[{"id":"label","src":"title","at":0,"in":0,"track":0,"duration":12,"rect":[20,10,280,140]}]})
}

fn run(dir: &Path, args: &[&str], ok: bool) {
    let result = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        ok,
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn render(dir: &Path, doc: &Value, frame: u32) -> RgbaImage {
    fs::write(dir.join("card.json"), doc.to_string()).unwrap();
    let output = format!("frame-{frame}.png");
    run(
        dir,
        &[
            "--project",
            "card.json",
            "--at",
            &frame.to_string(),
            "-o",
            &output,
        ],
        true,
    );
    image::open(dir.join(output)).unwrap().to_rgba8()
}

fn bounds(img: &RgbaImage) -> [u32; 4] {
    let mut rect = [img.width(), img.height(), 0, 0];
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > 0 {
            rect[0] = rect[0].min(x);
            rect[1] = rect[1].min(y);
            rect[2] = rect[2].max(x);
            rect[3] = rect[3].max(y);
        }
    }
    rect
}

#[test]
fn aligned_multiline_coverage_is_clipped_and_straight_alpha() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut doc = card(
        json!({"type":"text","text":"AV\nAV","size":32,"line_height":48,
        "color":"#CC451180","alpha":0.5,"align":"left","valign":"top","weight":"semibold"}),
    );
    let a = render(dir, &doc, 0);
    let b = bounds(&a);
    assert!(b[0] >= 20 && b[0] < 30 && b[1] >= 10 && b[1] < 30, "{b:?}");
    assert!(b[3] - b[1] > 60);
    let solid = a.pixels().max_by_key(|p| p[3]).unwrap();
    assert_eq!(solid.0, [204, 69, 17, 64]);
    doc["media"]["title"]["align"] = json!("right");
    doc["media"]["title"]["valign"] = json!("bottom");
    let b = bounds(&render(dir, &doc, 1));
    assert!(
        b[2] < 300 && b[2] > 285 && b[3] < 150 && b[3] > 125,
        "{b:?}"
    );
}

#[test]
fn word_reveal_respects_the_generator_clock_on_out_of_order_seeks() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut doc = card(json!({
        "type":"text","text":"ONE TWO","size":32,"font":"mono",
        "tracking_em":[{"at":0,"value":0.1},{"at":12,"value":0}],
        "animator":{"opacity":0,"selector":{"basis":"words","shape":"ramp_up","end":0.5,
            "offset":[{"at":2,"value":-0.5},{"at":12,"value":1}]}}
    }));
    doc["clips"][0]["in"] = json!(2);
    let full = render(dir, &doc, 10);
    let early = render(dir, &doc, 0);
    let middle = render(dir, &doc, 5);
    assert!(early.pixels().all(|p| p[3] == 0));
    assert!(bounds(&middle)[2] < 160);
    assert!(bounds(&full)[2] > 210);
    assert_eq!(full, render(dir, &doc, 10));
}

#[test]
fn local_font_checksum_and_project_relative_path_survive_conversion() {
    let Some(path) = [
        "C:/Windows/Fonts/arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ]
    .into_iter()
    .map(Path::new)
    .find(|p| p.is_file()) else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = fs::read(path).unwrap();
    fs::write(dir.join("type.ttf"), &bytes).unwrap();
    let mut doc = card(
        json!({"type":"text","text":"Unit 24","size":48,"font":"type.ttf",
        "font_sha256":format!("{:x}",Sha256::digest(&bytes))}),
    );
    let original = render(dir, &doc, 0);
    assert!(bounds(&original)[2] > 160);
    run(
        dir,
        &["project", "convert", "card.json", "-o", "edit/film.json"],
        true,
    );
    run(
        dir,
        &["--project", "edit/film.json", "--at", "0", "-o", "copy.png"],
        true,
    );
    assert_eq!(
        original,
        image::open(dir.join("copy.png")).unwrap().to_rgba8()
    );
    doc["media"]["title"]["font_sha256"] = json!("0".repeat(64));
    fs::write(dir.join("bad.json"), doc.to_string()).unwrap();
    run(dir, &["project", "validate", "bad.json"], false);
}

#[test]
fn invalid_generators_fail_before_output() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for fields in [
        json!({"text":"  "}),
        json!({"text":"tabs\there"}),
        json!({"size":5}),
        json!({"font":"mono","weight":"bold"}),
        json!({"line_height":0}),
        json!({"animator":{"tx":1,"selector":{"end":0}}}),
        json!({"text":"a\nb","tracking_em":0.4}),
        json!({"animator":{"opacity":1.1}}),
    ] {
        let mut spec = json!({"type":"text","text":"mark"});
        spec.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        fs::write(dir.join("bad.json"), card(spec).to_string()).unwrap();
        run(
            dir,
            &["--project", "bad.json", "--at", "0", "-o", "bad.png"],
            false,
        );
        assert!(!dir.join("bad.png").exists());
    }
}

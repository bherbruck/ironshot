#![cfg(feature = "cli")]
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn project(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .arg("project")
        .args(args)
        .output()
        .unwrap()
}
fn success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}
fn svg(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = vec!["svg", "cut.json", "--input", "icon.svg"];
    cmd.extend(args);
    project(dir, &cmd)
}
fn empty(dir: &Path) {
    fs::write(
        dir.join("cut.json"),
        r#"{"version":1,"size":[64,64],"rate":"30","media":{},"clips":[]}"#,
    )
    .unwrap();
}

#[test]
fn editable_svg_layers_and_guard_match_reference_plan() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    empty(dir);
    fs::write(dir.join("icon.svg"),r##"<?xml version="1.0"?>
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" width="16px" fill-opacity=".5">
      <title>Index</title>
      <g color="red" opacity=".5">
        <path fill="blue" style="fill:currentColor; opacity:.5" d="M1 1 h8 v7 m0 0"/>
      </g>
      <circle cx="8" cy="8" r="3px" fill="none" stroke="rgb(0,128,255)" stroke-opacity=".5" stroke-width="2"/>
      <rect x="11" y="1" width="4" height="6" fill="#abc" fill-opacity="1"/>
    </svg>"##).unwrap();
    let args = ["--duration", "1s", "--json"];
    let plan: Value = serde_json::from_slice(&success(svg(dir, &args))).unwrap();
    assert_eq!(
        plan["revision"],
        "812d9bb49392ea5932033111d6441cac76f3249447247c317c005e14971928ef"
    );
    assert_eq!(plan["groups"], 2);
    assert_eq!(plan["paths"], 3);
    assert_eq!(plan["commands"], 19);
    assert_eq!(plan["end"], 30);
    let ops = &plan["ops"];
    assert_eq!(ops[0]["op"], "guard");
    assert_eq!(ops[1]["id"], "svg");
    assert_eq!(ops[2]["group"]["parent"], "svg");
    assert_eq!(ops[3]["source"]["fill"], "#ff000080");
    assert_eq!(ops[4]["clip"]["opacity"], 0.25);
    assert_eq!(ops[5]["source"]["stroke"], "#0080ff80");
    assert_eq!(ops[7]["source"]["fill"], "#aabbcc");
    assert_eq!(ops[8]["clip"]["track"], 3);
    let emitted = success(svg(dir, &["--duration", "30", "--emit-ops"]));
    assert_eq!(serde_json::from_slice::<Value>(&emitted).unwrap(), *ops);
    fs::write(dir.join("ops.json"), emitted).unwrap();
    success(project(
        dir,
        &[
            "apply", "cut.json", "--ops", "ops.json", "--out", "art.json",
        ],
    ));
    success(project(dir, &["validate", "art.json"]));
    let copy: Value = serde_json::from_slice(&fs::read(dir.join("art.json")).unwrap()).unwrap();
    assert_eq!(copy["media"]["svg.p001.path"]["type"], "path");
    assert_eq!(copy["clips"][0]["parent"], "svg.g001");
    assert_eq!(copy["groups"]["svg.g001"]["parent"], "svg");
    assert!(
        !project(
            dir,
            &["apply", "art.json", "--ops", "ops.json", "--dry-run"]
        )
        .status
        .success()
    );
}

#[test]
fn applies_scaled_marker_placement_and_roundtrips_visible_pixels() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let doc = json!({"version":1,"size":[64,64],"rate":"24","media":{"base":{"type":"solid","color":"#000000"}},
    "clips":[{"id":"bg","src":"base","track":0,"at":0,"duration":24,"in":0}],"markers":{"title":6}});
    fs::write(dir.join("cut.json"), doc.to_string()).unwrap();
    fs::write(
        dir.join("icon.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">
      <g transform="translate(2 0)"><rect x="1" y="1" width="8" height="8" rx="1" fill="red"/></g>
    </svg>"#,
    )
    .unwrap();
    let args = [
        "--at", "@title", "--scale", "2", "--offset", "12", "10", "--track", "4", "--prefix",
        "badge", "--out", "art.json",
    ];
    success(svg(dir, &args));
    let saved: Value = serde_json::from_slice(&fs::read(dir.join("art.json")).unwrap()).unwrap();
    assert_eq!(saved["clips"][1]["id"], "badge.p001");
    assert_eq!(saved["clips"][1]["track"], 4);
    assert_eq!(saved["clips"][1]["at"], 6);
    assert_eq!(saved["clips"][1]["duration"], 18);
    assert_eq!(saved["clips"][1]["rect"], json!([0, 0, 32, 32]));
    assert_eq!(
        saved["groups"]["badge.g001"]["transform"]["tx"].as_f64(),
        Some(4.)
    );
    fs::remove_file(dir.join("icon.svg")).unwrap();
    for (at, red) in [("5", false), ("6", true)] {
        let name = format!("frame{at}.png");
        success(project(
            dir,
            &["still", "art.json", "--at", at, "--out", &name],
        ));
        let image = image::open(dir.join(name)).unwrap().to_rgb8();
        assert_eq!(image.get_pixel(25, 19)[0] > 150, red);
        assert!(image.get_pixel(13, 12)[0] < 20);
    }
}

#[test]
fn unsupported_artwork_and_overflow_are_atomic() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    empty(dir);
    let mark = "<rect width='4' height='4'/>";
    for invalid in [
        "<text>bad</text>",
        "<style/>",
        "<metadata><script/></metadata>",
        "<g style='filter:url(#x)'/>",
        "<g opacity='.25'><circle r='2'/><circle r='3'/></g>",
        "<path d='M2 2 A5 5 0 1 0 8 8'/>",
        "<g transform='scale(1 2)'/>",
        "<path d='M1 1C2 64 6 64 9 1Z'/>",
        "<g transform='translate(9,0)'><rect width='10' height='4'/></g>",
        "<path fill='none' stroke='black' d='M1 1L10 10'/>",
        "<g fill-rule='evenodd'/>",
        "<path d='M1 1 L2 2' fill='none'/>",
        "<path d='M1 1 T3'/>",
    ] {
        fs::write(
            dir.join("icon.svg"),
            format!(
                "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>{mark}{invalid}</svg>"
            ),
        )
        .unwrap();
        let out = svg(dir, &["--duration", "12", "--out", "bad.json"]);
        assert!(
            !out.status.success() && !dir.join("bad.json").exists(),
            "{invalid}"
        );
    }
    fs::write(
        dir.join("icon.svg"),
        format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'>{mark}{mark}</svg>"),
    )
    .unwrap();
    assert!(
        !svg(dir, &["--duration", "1", "--track", "65535"])
            .status
            .success()
    );
    assert!(
        !svg(dir, &["--duration", "1", "--offset", "49", "0"])
            .status
            .success()
    );
    assert!(!svg(dir, &[]).status.success());
}

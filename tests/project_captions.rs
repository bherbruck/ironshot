#![cfg(feature = "cli")]
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};
fn film(dir: &Path) {
    fs::write(
        dir.join("p.json"),
        json!({"version":1,"rate":"30000/1001","size":[640,360],
        "media":{"bg":{"type":"solid","color":"#000000"}},
        "clips":[{"id":"c1","src":"bg","at":0,"in":0,"duration":120,"track":0}]})
        .to_string(),
    )
    .unwrap();
}
fn run(dir: &Path, file: &str, args: &[&str], ok: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(["project", "captions", file, "--input", "captions"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        ok,
        "{args:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    if ok {
        serde_json::from_slice(&result.stdout).unwrap()
    } else {
        Value::Null
    }
}
#[test]
fn reference_srt_plans_and_commits_editable_title() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    film(dir);
    fs::write(
        dir.join("captions"),
        "\u{feff}1\r\n00:00:00,000 --> 00:00:01,000\r\n{\\an8}<i>Hello</i> <b>world</b>\r\n",
    )
    .unwrap();
    let reply = run(dir, "p.json", &["--json"], true);
    assert_eq!(
        reply["ops"],
        json!([
            {"op":"guard","revision":"bd4c367054e74f40c01691d6f9b0dbcf40120752ef20bec2b8fb5fef35d9e14f"},
            {"op":"generate","id":"cc.s0001.text","source":{"type":"text","text":"Hello world","size":54,"weight":"semibold","color":"#FFFFFF"}},
            {"op":"add","clip":{"id":"cc.s0001","src":"cc.s0001.text","track":2,"at":0,"in":0,"duration":30,"rect":[52,178,536,154]}}
        ])
    );
    assert_eq!(run(dir, "p.json", &["--emit-ops"], true), reply["ops"]);
    run(dir, "p.json", &["-o", "next.json"], true);
    run(dir, "p.json", &["-o", "next.json"], false);
    run(dir, "next.json", &[], false);
    let again = run(dir, "next.json", &["--update", "--emit-ops"], true);
    assert_eq!(again.as_array().unwrap().len(), 1);
    fs::write(
        dir.join("captions"),
        "1\n00:00:00,000 --> 00:00:00,900\n<font face='A > B'>Step</font><br />1 < 2\n",
    )
    .unwrap();
    let edit = run(dir, "next.json", &["--update", "--emit-ops"], true);
    assert_eq!(edit[1]["source"]["text"], "Step\n1 < 2");
    assert_eq!(
        edit[2],
        json!({"op":"set","id":"cc.s0001","fields":{"duration":27}})
    );
}
#[test]
fn word_groups_generate_hold_masks_and_backings() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    film(dir);
    fs::write(dir.join("captions"),r#"{"words":[{"text":"First","start":0.01,"end":0.21},{"text":"cue.","start":0.28,"end":0.73},{"text":"Second!","start":1,"end":1.9}]}"#).unwrap();
    let args = ["--active-color", "#fcb604", "--size", "32", "--plate"];
    let report = run(dir, "p.json", &args, true);
    assert_eq!(report["words"], 3);
    assert_eq!(report["cues"], 2);
    assert_eq!(report["active_frames"], 48);
    assert_eq!(report["gap_frames"], 8);
    assert_eq!(report["highlighted_words"], 3);
    assert_eq!(report["ops"][2]["source"]["text"], "First cue.");
    let accent = &report["ops"][10]["clip"];
    assert_eq!(accent["id"], "cc.w0001.accent");
    assert_eq!(accent["effects"][0]["shape"], "rounded_box");
    assert_eq!(
        accent["transform"]["opacity"],
        json!([
            {"at":0,"value":1,"ease":"hold"},{"at":6,"value":0,"ease":"hold"},
            {"at":8,"value":1,"ease":"hold"},{"at":21,"value":0,"ease":"hold"}
        ])
    );
    let mut save = args.to_vec();
    save.extend(["-o", "next.json"]);
    run(dir, "p.json", &save, true);
    let rendered = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args([
            "project",
            "still",
            "next.json",
            "--at",
            "2",
            "-o",
            "label.png",
        ])
        .output()
        .unwrap();
    assert!(
        rendered.status.success(),
        "{}",
        String::from_utf8_lossy(&rendered.stderr)
    );
    let img = image::open(dir.join("label.png")).unwrap().to_rgb8();
    assert!(img.pixels().any(|p| p[0] > 180 && p[1] > 100 && p[2] < 60));
    assert!(img.pixels().any(|p| p[0] > 200 && p[1] > 200 && p[2] > 200));
}
#[test]
fn clipping_decimal_boundaries_and_input_rejections() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    film(dir);
    let input = dir.join("captions");
    fs::write(&input,r#"{"words":[{"text":"Before.","start":-2,"end":-1},{"text":"Exact","start":0.100100000000000001,"end":5}]}"#).unwrap();
    run(dir, "p.json", &[], false);
    let report = run(dir, "p.json", &["--clip-to-cut"], true);
    assert_eq!(report["start"], 4);
    assert_eq!(report["end"], 120);
    assert_eq!(report["truncation"]["dropped"], 1);
    assert_eq!(report["truncation"]["shortened"], 1);
    assert_eq!(report["ops"][2]["clip"]["id"], "cc.w0002");
    for bad in [
        "1\n00:00:00,000 --> 00:00:01,000\n<i></i>",
        "1\n00:00:00,001 --> 00:00:00,002\nTiny",
        "1\n00:00:00,000 --> 00:00:00,500\nA\n\n1\n00:00:01,000 --> 00:00:02,000\nB",
        r#"{"words":[{"text":"A","start":0,"end":1},{"text":"B","start":0.9,"end":2}]}"#,
    ] {
        fs::write(&input, bad).unwrap();
        run(dir, "p.json", &["-o", "bad.json"], false);
        assert!(!dir.join("bad.json").exists());
    }
    fs::write(&input, "1\n00:00:00,000 --> 00:00:01,000\nSolid").unwrap();
    run(dir, "p.json", &["--track", "0"], false);
    run(dir, "p.json", &["--active-color", "#aabbcc"], false);
}

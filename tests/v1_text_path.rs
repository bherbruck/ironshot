#![cfg(feature = "cli")]

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn project() -> Value {
    json!({"version":1,"size":[320,160],"rate":"24",
        "media":{
            "rail":{"type":"path","viewbox":[280,140],"stroke":"#ff0000","stroke_width":8,
                "commands":[
                    {"at":20,"value":[["M",0,70],["C",80,30,200,30,280,70]]},
                    {"at":30,"value":[["M",0,130],["C",80,90,200,90,280,130]]}
                ]},
            "type":{"type":"text","text":"AXIS","size":24,"text_path":"rail",
                "tracking_em":0.08,"path_offset":0,"animator":{"ty":2},
                "path_progress":[{"at":2,"value":100},{"at":12,"value":0}]}
        },
        "clips":[{"id":"label","src":"type","at":0,"in":2,"track":0,"duration":12,"rect":[20,10,280,140]}]})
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
        "{args:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn reverse_progress_follows_the_clip_clock_without_painting_the_guide() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("scene.json"), project().to_string()).unwrap();
    run(
        dir,
        &["project", "convert", "scene.json", "-o", "movie.json"],
        true,
    );
    let draw = |file: &str, frame: u32| {
        let output = format!("{file}-{frame}.png");
        run(
            dir,
            &["--project", file, "--at", &frame.to_string(), "-o", &output],
            true,
        );
        image::open(dir.join(output)).unwrap().to_rgba8()
    };
    let end = draw("scene.json", 10);
    let start = draw("scene.json", 0);
    assert_eq!(end, draw("movie.json", 10));
    let top = |img: &image::RgbaImage| {
        img.enumerate_pixels()
            .find(|(_, _, p)| p[3] > 128)
            .unwrap()
            .1
    };
    assert!(top(&start).abs_diff(top(&end) + 60) <= 1);
    assert!(
        start
            .pixels()
            .filter(|p| p[3] > 128)
            .all(|p| p[0] == p[1] && p[1] == p[2])
    );
}

#[test]
fn rejects_missing_closed_degenerate_and_overflowing_guides() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for (pointer, value) in [
        ("/media/type/text_path", json!("missing")),
        ("/media/type/text", json!("A\nB")),
        ("/media/type/path_progress", json!(101)),
        ("/media/type/path_offset", json!(270)),
        (
            "/media/rail/commands/1/value/1",
            json!(["C", 80, 0, 200, 90, 280, 130]),
        ),
        (
            "/media/rail/commands",
            json!([["M", 0, 70], ["L", 280, 70]]),
        ),
    ] {
        let mut doc = project();
        *doc.pointer_mut(pointer).unwrap() = value;
        fs::write(dir.join("bad.json"), doc.to_string()).unwrap();
        run(
            dir,
            &["--project", "bad.json", "--at", "0", "-o", "bad.png"],
            false,
        );
        assert!(!dir.join("bad.png").exists());
    }
    for commands in [
        json!([["M", 0, 70], ["L", 280, 70], ["Z"]]),
        json!([["M", 0, 70], ["L", 0, 70], ["L", 280, 70]]),
        json!([["M", 0, 70], ["L", 120, 70], ["M", 130, 70], ["L", 280, 70]]),
    ] {
        let mut doc = project();
        doc["media"]["type"]
            .as_object_mut()
            .unwrap()
            .remove("path_progress");
        doc["media"]["rail"]["commands"] = commands;
        fs::write(dir.join("bad.json"), doc.to_string()).unwrap();
        run(
            dir,
            &["--project", "bad.json", "--at", "0", "-o", "bad.png"],
            false,
        );
        assert!(!dir.join("bad.png").exists());
    }
}

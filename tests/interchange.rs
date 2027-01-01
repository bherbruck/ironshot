#![cfg(feature = "cli")]
use std::{fs, process::Command};
#[test]
fn browser_edits_keep_shot_timing_through_native_seeks() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let project = r#"{"fps":25,"tracks":[[
        {"start":0,"end":7,"demo":"bearing",
         "keys":[[0,0.4],[7,0.4]],
         "camera_keys":[{"frame":0},{"frame":2,"orbit":20,"roll":8,"pan_x":0.05}]},
        {"start":4,"end":10,"demo":"planetary","transition":"black",
         "camera_keys":[{"frame":1,"ortho":true}]}]]}"#;
    fs::write(path("film.json"), project).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ironshot"))
            .current_dir(dir.path())
            .args(["--project", "film.json", "--width", "96", "--height", "54"])
            .args(args)
            .output()
            .unwrap()
    };
    let render = |args: &[&str]| {
        let output = run(args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    render(&["-o", "frames"]);
    let frame = |n: u32| fs::read(path(&format!("frames/f{n:06}.png"))).unwrap();
    assert_ne!(frame(0), frame(1));
    assert_eq!(frame(2), frame(3));
    for i in [9, 5, 1] {
        render(&["--at", &i.to_string(), "--limit", "1", "-o", "seek.png"]);
        assert_eq!(frame(i), fs::read(path("seek.png")).unwrap());
    }
    for (name, extra, expected) in [("a.gif", vec![], 40), ("b.gif", vec!["--fps", "20"], 50)] {
        let mut args = vec!["-o", name];
        args.extend(extra);
        render(&args);
        let mut reader = gif::DecodeOptions::new()
            .read_info(fs::File::open(path(name)).unwrap())
            .unwrap();
        let mut elapsed = 0;
        while let Some(frame) = reader.read_next_frame().unwrap() {
            elapsed += frame.delay;
        }
        assert_eq!(elapsed, expected);
    }
    for (bad, message) in [
        (project.replace("25", "0"), "project fps"),
        (
            project.replace("\"frame\":2", "\"frame\":0"),
            "strictly increasing",
        ),
        (project.replace("black", "cut"), "cut"),
    ] {
        fs::write(path("film.json"), bad).unwrap();
        let out = run(&["-o", "bad"]);
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && error.to_lowercase().contains(message),
            "{error}"
        );
    }
}

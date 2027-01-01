#![cfg(feature = "cli")]
use std::{
    fs::{self, File},
    path::Path,
    process::Command,
};

fn render(dir: &Path, args: &[&str]) {
    let run = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(["--width", "96", "--height", "54", "--frames", "6"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn studio_panel_overrides_affect_preview_and_require_a_valid_rig() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (shape, angle, file) in [
        ("ellipse", "82", "round.png"),
        ("rectangle", "82", "rect.png"),
        ("ellipse", "180", "wide.png"),
    ] {
        render(
            dir,
            &[
                "--studio",
                "focus",
                "--light-shape",
                shape,
                "--spread",
                angle,
                "-o",
                file,
            ],
        );
    }
    let round = fs::read(dir.join("round.png")).unwrap();
    for file in ["rect.png", "wide.png"] {
        assert!(fs::read(dir.join(file)).unwrap() != round);
    }
    for args in [
        &["--spread", "40"][..],
        &["--studio", "focus", "--spread", "0"],
        &["--studio", "focus", "--spread", "NaN"],
        &["--studio", "catalog", "--spread", "181"],
    ] {
        let status = Command::new(env!("CARGO_BIN_EXE_ironshot"))
            .current_dir(dir)
            .args(args)
            .args(["-o", "bad.png"])
            .output()
            .unwrap();
        assert!(!status.status.success());
        assert!(String::from_utf8_lossy(&status.stderr).contains("spread"));
        assert!(!dir.join("bad.png").exists());
    }
}

#[test]
fn path_guiding_checks_the_training_budget_and_backend_before_rendering() {
    let dir = tempfile::tempdir().unwrap();
    let reject = |args: &[&str], expected: &str| {
        let run = Command::new(env!("CARGO_BIN_EXE_ironshot"))
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(
            !run.status.success() && stderr.contains(expected),
            "{args:?}: {stderr}"
        );
    };
    for budget in ["0", "10000001"] {
        reject(&["--gpu", "--trace", "1", "--guide", budget], "--guide");
    }
    reject(&["--guide", "1"], "positive --trace");
    reject(
        &["--gpu", "--trace", "0", "--guide", "1"],
        "positive --trace",
    );
    reject(
        &["--gpu", "--trace", "1", "--guide", "1", "--bounces", "0"],
        "at least one bounce",
    );
    reject(
        &["--gpu", "--cycles", "--trace", "1", "--guide", "1"],
        "--cycles",
    );
    reject(
        &["--gpu", "--trace", "1", "--guide", "1", "-o", "scene.blend"],
        "--guide requires rendered output",
    );
    // This reaches backend selection with a valid guide, without an adapter.
    reject(
        &["--gpu", "--trace", "1", "--guide", "10000000", "--adaptive"],
        "GPU adaptive sampling needs --cycles",
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn project_commands_forward_guiding_and_bounces() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("shot.json"),
        r#"{"size":[24,16],"tracks":[[{"start":0,"end":1,"material":"plastic"}]]}"#,
    )
    .unwrap();
    let run = |command: &str, bounces: &str| {
        Command::new(env!("CARGO_BIN_EXE_ironshot"))
            .current_dir(dir.path())
            .args([
                "project",
                command,
                "shot.json",
                "--trace",
                "1",
                "--guide",
                "128",
            ])
            .args(["--bounces", bounces, "-o", "guided.png"])
            .output()
            .unwrap()
    };
    let invalid = run("render", "0");
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("at least one bounce"));
    let valid = run("still", "1");
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );
    assert!(
        fs::read(dir.path().join("guided.png"))
            .unwrap()
            .starts_with(b"\x89PNG")
    );
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a GPU"]
fn gpu_path_guiding_renders_a_native_still() {
    let dir = tempfile::tempdir().unwrap();
    render(
        dir.path(),
        &[
            "--gpu",
            "--trace",
            "2",
            "--guide",
            "512",
            "--material",
            "plastic",
            "-o",
            "guided.png",
        ],
    );
    assert!(
        fs::read(dir.path().join("guided.png"))
            .unwrap()
            .starts_with(b"\x89PNG")
    );
}

#[test]
fn sequence_seeking_gif_timing_and_model_input() {
    let dir = std::env::temp_dir().join(format!(
        "ironshot-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    render(&dir, &["-o", "frames"]);
    render(&dir, &["--at", "3", "-o", "seek.png"]);
    let png = fs::read(dir.join("seek.png")).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(png, fs::read(dir.join("frames/f000003.png")).unwrap());
    assert_ne!(png, fs::read(dir.join("frames/f000000.png")).unwrap());

    render(&dir, &["-o", "loop.gif", "--shutter", "2", "--scale", "2"]);
    let mut reader = gif::DecodeOptions::new()
        .read_info(File::open(dir.join("loop.gif")).unwrap())
        .unwrap();
    assert_eq!((reader.width(), reader.height()), (96, 54));
    let mut delays = Vec::new();
    while let Some(frame) = reader.read_next_frame().unwrap() {
        delays.push(frame.delay)
    }
    drop(reader);
    assert_eq!(delays.len(), 6);
    assert_eq!(delays.iter().sum::<u16>(), 25);

    fs::write(dir.join("test.obj"), "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
    render(
        &dir,
        &[
            "test.obj",
            "--z-up",
            "--ortho",
            "--trace",
            "1",
            "-o",
            "model.png",
        ],
    );
    assert!(dir.join("model.png").is_file());
    render(
        &dir,
        &[
            "--studio",
            "strip",
            "--trace",
            "12",
            "--adaptive",
            "--bevel",
            "0.02",
            "--denoise",
            "--transparent",
            "--scale",
            "2",
            "-o",
            "product.exr",
        ],
    );
    let image = exr::prelude::read_first_flat_layer_from_file(dir.join("product.exr")).unwrap();
    let channels = &image.layer_data.channel_data.list;
    let channel = |name: &str| {
        &channels
            .iter()
            .find(|c| c.name.to_string() == name)
            .unwrap()
            .sample_data
    };
    use exr::prelude::FlatSamples;
    let FlatSamples::F32(a) = channel("A") else {
        panic!("expected floating alpha")
    };
    assert!(a.contains(&0.) && a.contains(&1.) && a.iter().any(|x| *x > 0. && *x < 1.));
    for name in ["R", "G", "B", "Depth.NDC"] {
        assert!(matches!(channel(name), FlatSamples::F32(_)));
    }
    for name in ["Part.ID", "Face.ID"] {
        assert!(matches!(channel(name), FlatSamples::U32(_)));
    }
    render(
        &dir,
        &[
            "--studio",
            "softbox",
            "--trace",
            "3",
            "--temporal",
            "--shutter",
            "2",
            "--vignette",
            "0.4",
            "--grain",
            "0.01",
            "--bloom",
            "0.2",
            "-o",
            "graded.gif",
        ],
    );
    assert!(
        fs::read(dir.join("graded.gif"))
            .unwrap()
            .starts_with(b"GIF89a")
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn project_seek_matches_a_layered_dissolve() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("film.json");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ironshot"))
            .current_dir(dir.path())
            .args(["--width", "96", "--height", "54", "--project", "film.json"])
            .args(args)
            .output()
            .unwrap()
    };
    fs::write(
        &file,
        r#"{"tracks":[
        [{"start":0,"end":5,"orbit":[0,30]},
         {"start":3,"end":7,"material":"copper","keys":[[0,1],[4,0]]}],
        [{"start":2,"end":6,"opacity":0.4,"zoom":[0.4,0.6],"transparent":true}]
    ]}"#,
    )
    .unwrap();
    for args in [vec!["-o", "frames"], vec!["--at", "4", "-o", "seek.png"]] {
        let res = run(&args);
        assert!(
            res.status.success(),
            "{}",
            String::from_utf8_lossy(&res.stderr)
        );
    }
    let seq = dir.path().join("frames");
    assert_eq!(fs::read_dir(&seq).unwrap().count(), 7);
    let seek = fs::read(dir.path().join("seek.png")).unwrap();
    assert_eq!(seek, fs::read(seq.join("f000004.png")).unwrap());
    assert_ne!(seek, fs::read(seq.join("f000003.png")).unwrap());
    assert!(!run(&["--at", "7"]).status.success());
    assert!(
        run(&["--at", "3", "--limit", "2", "--grain", "0.2", "-o", "chunk"])
            .status
            .success()
    );
    assert_eq!(fs::read_dir(dir.path().join("chunk")).unwrap().count(), 2);
    assert!(
        run(&["--at", "4", "--grain", "0.2", "-o", "grain.png"])
            .status
            .success()
    );
    assert_eq!(
        fs::read(dir.path().join("chunk/f000004.png")).unwrap(),
        fs::read(dir.path().join("grain.png")).unwrap()
    );
    fs::write(&file, r#"{"tracks":[[{"start":0,"end":12,"pins":[{"point":[0,0,0],"uv":[[0.3,0.5],[0.7,0.5]]}]}]]}"#).unwrap();
    assert!(run(&["-o", "left.png"]).status.success());
    assert!(run(&["--at", "11", "-o", "right.png"]).status.success());
    assert_ne!(
        fs::read(dir.path().join("left.png")).unwrap(),
        fs::read(dir.path().join("right.png")).unwrap()
    );
    for bad in [
        r#"{"tracks":[]}"#,
        r#"{"tracks":[[{"start":0,"end":4,"keys":[[0,1],[3,0]]}]]}"#,
        r#"{"tracks":[[{"start":0,"end":4,"ignore_me":5}]]}"#,
        r#"{"tracks":[[{"start":4,"end":4}]]}"#,
    ] {
        fs::write(&file, bad).unwrap();
        assert!(!run(&[]).status.success());
    }
}

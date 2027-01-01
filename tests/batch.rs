#![cfg(feature = "cli")]
use std::{fs, path::Path, process::Command};

fn cli(dir: &Path, options: &[&str], ok: bool) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(["--width", "72", "--height", "48", "-o", "frames"])
        .args(options)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.success(), ok, "{stderr}");
    stderr.into_owned()
}

#[test]
fn repartition_repairs_only_missing_or_damaged_frames() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let run = |shard: &str| {
        cli(
            dir,
            &["--at", "12", "--frames", "7", "--shard", shard],
            true,
        )
    };
    assert!(run("2/3").contains("2 rendered"));
    let frame = |n| dir.join(format!("frames/f{n:06}.png"));
    assert!(frame(13).exists() && frame(16).exists() && !frame(12).exists());
    assert!(run("1/3").contains("3 rendered"));
    assert!(run("3/3").contains("2 rendered"));
    let resume = || cli(dir, &["--frames", "7", "--at", "12", "--resume"], true);
    assert!(resume().contains("7 verified, 0 rendered"));
    let expected = fs::read(frame(15)).unwrap();
    fs::write(frame(15), b"truncated").unwrap();
    fs::remove_file(frame(17)).unwrap();
    fs::remove_file(dir.join("frames/.ironshot/f000013.sha256")).unwrap();
    assert!(resume().contains("4 verified, 3 rendered"));
    assert_eq!(expected, fs::read(frame(15)).unwrap());
    assert!(run("2/2").contains("3 verified, 0 rendered"));
    assert!(
        cli(
            dir,
            &["--frames", "7", "--at", "12", "--resume", "--zoom", "2"],
            false
        )
        .contains("changed")
    );
    cli(dir, &["--frames", "7"], false);
}

#[test]
fn project_overrides_are_typed_and_dependencies_invalidate_the_job() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let text = r#"{"tracks":[[{"start":0,"end":2,"input":"part.obj","zoom":[1,1]}]]}"#;
    fs::write(dir.join("edit.json"), text).unwrap();
    let object = dir.join("part.obj");
    fs::write(&object, b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
    let run = |setting: &str, ok| {
        cli(
            dir,
            &[
                "--project",
                "edit.json",
                "--set",
                setting,
                "--resume",
                "--exr-sequence",
            ],
            ok,
        )
    };
    for invalid in [
        "tracks.0.0.misspelled=0",
        "tracks.2.0.zoom=[1,2]",
        "tracks.0.0.zoom.0=false",
        "tracks.0.0.zoom.1=no",
    ] {
        run(invalid, false);
    }
    let key = "tracks.0.0.zoom.0=1.3";
    assert!(run(key, true).contains("2 rendered"));
    assert!(dir.join("frames/f000001.exr").exists());
    assert!(run(key, true).contains("2 verified"));
    assert_eq!(text, fs::read_to_string(dir.join("edit.json")).unwrap());
    assert!(run("tracks.0.0.zoom.0=1.4", false).contains("changed"));
    fs::write(object, b"v 0 0 0\nv 3 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
    assert!(run(key, false).contains("changed"));
}

#[test]
fn rejects_unsafe_or_ambiguous_resume() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for opts in [
        ["--shard", "0/3"],
        ["--shard", "2/1"],
        ["--resume", "--temporal"],
        ["--resume", "--bench"],
    ] {
        cli(dir, &opts, false);
    }
    cli(dir, &["--frames", "1"], true);
    assert!(cli(dir, &["--resume"], false).contains("empty directory"));
}

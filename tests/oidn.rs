#![cfg(all(feature = "cli", not(target_arch = "wasm32")))]

use image::RgbaImage;
use std::{env, fs, path::Path, process::Command};

fn cli(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ironshot"));
    command.current_dir(dir);
    command
}

// Keep the failure cases independent of any system installation. An explicit
// missing runtime must never silently select the built-in denoiser.
fn without_runtime(dir: &Path) -> Command {
    let mut command = cli(dir);
    let missing = dir
        .join("missing-oidn")
        .with_extension(env::consts::DLL_EXTENSION);
    command
        .env("IRONSHOT_OIDN", missing)
        .env("IRONSHOT_BLENDER", dir.join("missing-blender"));
    command
}

fn reject(command: &mut Command, expected: &str) {
    let output = command.output().unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && error.contains(expected),
        "{command:?}\n{error}"
    );
}

#[test]
fn oidn_checks_renderer_and_device_options_before_loading_the_runtime() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for (args, expected) in [
        (&["--oidn"][..], "--trace"),
        (&["--oidn-device", "cpu", "--trace", "1"], "--oidn"),
        (&["--oidn", "--oidn-device", "unknown"], "--oidn-device"),
        (&["--oidn", "--trace", "1", "--temporal"], "--temporal"),
        (&["--oidn", "--trace", "1", "--cycles"], "--cycles"),
        (
            &[
                "--oidn",
                "--trace",
                "1",
                "--multilayer",
                "--lighting-passes",
                "-o",
                "passes.exr",
            ],
            "--lighting-passes",
        ),
    ] {
        reject(without_runtime(dir).args(args), expected);
    }
    // Each device spelling must parse on any host. A zero sample budget
    // stops validation before trying to initialize a physical device.
    for device in ["cpu", "auto", "cuda", "hip", "sycl", "metal"] {
        reject(
            without_runtime(dir).args(["--oidn", "--oidn-device", device, "--trace", "0"]),
            "--trace",
        );
    }
    for output in ["model.glb", "scene.blend", "sound.wav"] {
        reject(
            without_runtime(dir).args(["--trace", "1", "--oidn", "-o", output]),
            "--oidn",
        );
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
}

fn project(dir: &Path) {
    // A partially opaque layer exercises alpha through both the scene filter
    // and the project compositor. The built-in bearing uses no external files.
    fs::write(
        dir.join("shot.json"),
        r#"{"size":[128,96],"tracks":[[{"start":0,"end":1,"studio":"focus","transparent":true,"opacity":0.75}]]}"#,
    )
    .unwrap();
}

#[test]
fn missing_runtime_is_an_error_only_when_oidn_is_selected() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    project(dir);
    for prefix in [
        &[][..],
        &["--project", "shot.json"],
        &["project", "still", "shot.json"],
        &["project", "render", "shot.json"],
    ] {
        reject(
            without_runtime(dir).args(prefix).args([
                "--width",
                "24",
                "--height",
                "16",
                "--trace",
                "1",
                "--oidn",
                "--oidn-device",
                "cpu",
                "-o",
                "filtered.png",
            ]),
            "OIDN",
        );
        assert!(!dir.join("filtered.png").exists());
    }
    let result = without_runtime(dir)
        .args([
            "--width",
            "24",
            "--height",
            "16",
            "--trace",
            "1",
            "--denoise",
            "-o",
            "guided.png",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        image::image_dimensions(dir.join("guided.png")).unwrap(),
        (24, 16)
    );
}

fn render(dir: &Path, args: &[&str], output: &str) -> RgbaImage {
    let result = cli(dir)
        .args(args)
        .args(["--trace", "4", "--bounces", "2", "-o", output])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{args:?}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let image = image::open(dir.join(output)).unwrap().into_rgba8();
    assert_eq!(image.dimensions(), (128, 96));
    image
}

fn assert_filtered(source: &RgbaImage, filtered: &RgbaImage) {
    let mut changed = 0;
    let mut visible = 0;
    let mut lit = 0;
    for (a, b) in source.pixels().zip(filtered.pixels()) {
        assert_eq!(a[3], b[3], "denoising must preserve the coverage channel");
        if a[3] > 0 {
            visible += 1;
            changed += usize::from(a != b);
            lit += usize::from(b.0[..3] != [0; 3]);
        }
    }
    assert!(visible > 100 && visible < source.len() / 4);
    assert!(source.pixels().any(|p| (1..255).contains(&p[3])));
    assert!(lit > visible / 2, "denoised image lost the subject");
    assert!(
        changed > visible / 10,
        "only {changed} of {visible} visible pixels changed"
    );
}

#[test]
#[ignore = "requires an OIDN runtime via IRONSHOT_OIDN or IRONSHOT_BLENDER"]
fn oidn_alone_filters_rgb_and_keeps_transparent_edges() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let args: &[&str] = &[
        "--width",
        "128",
        "--height",
        "96",
        "--studio",
        "focus",
        "--transparent",
    ];
    let raw = render(dir, args, "raw.png");
    let guided = render(dir, &[args, &["--denoise"]].concat(), "guided.png");
    let filtered = render(dir, &[args, &["--oidn"]].concat(), "oidn.png");
    assert_filtered(&raw, &filtered);
    assert_filtered(&guided, &filtered);
}

#[test]
#[ignore = "requires an OIDN runtime via IRONSHOT_OIDN or IRONSHOT_BLENDER"]
fn project_still_filters_the_scene_before_layer_opacity() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    project(dir);
    let raw = render(dir, &["project", "still", "shot.json"], "source.png");
    let filtered = render(
        dir,
        &[
            "project",
            "still",
            "shot.json",
            "--oidn",
            "--oidn-device",
            "cpu",
            "--denoise",
        ],
        "filtered.png",
    );
    assert_filtered(&raw, &filtered);
    assert!(filtered.pixels().all(|p| p[3] <= 192));
}

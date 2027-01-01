#![cfg(all(feature = "cli", not(target_arch = "wasm32")))]

use ironshot::{
    Camera, Projection,
    glam::Mat4,
    import::{self, GltfOptions},
};
use std::{
    f32::consts::TAU,
    fs,
    path::Path,
    process::{Command, Output},
};

const OBJ: &str = "v 2 1 -3\nv 6 1 -3\nv 2 4 -3\nv 2 1 -1\nf 1 3 2\nf 1 2 4\nf 1 4 3\nf 2 3 4\n";

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn baked_orthographic_camera_orbits_a_stationary_off_center_obj() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("part.obj");
    fs::write(&input, OBJ).unwrap();
    let source = import::load(&input).unwrap();
    let output = run(
        dir.path(),
        &[
            "part.obj",
            "--bake-motion",
            "--ortho",
            "--frames",
            "8",
            "--fps",
            "4",
            "--pitch",
            "20",
            "-o",
            "orbit.glb",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut model = GltfOptions {
        scene: None,
        clip: Some(0),
    }
    .load(dir.path().join("orbit.glb"))
    .unwrap();
    assert_eq!(model.scene.instances.len(), 1);
    assert_eq!(model.cameras.len(), 1);
    let (lo, hi) = source.bounds().unwrap();
    let aspect = model.cameras[0].aspect_ratio.unwrap();
    let base = Camera::fit(lo, hi, aspect)
        .orthographic()
        .orbit(0., 20f32.to_radians());
    let motion = model.motion.clone().unwrap();
    assert_eq!(motion.duration(), 2.);
    let first = motion.camera_at(0, 0.).unwrap();
    assert!(matches!(first.projection, Projection::Orthographic { .. }));
    assert_eq!(first, motion.camera_at(0, 2.).unwrap());
    assert!(first.eye.distance(motion.camera_at(0, 1.).unwrap().eye) > 1.);
    // Compare at the actual baked keys, including after seeking backwards.
    for tick in [0, 1, 2, 3, 4, 5, 6, 7, 8, 3, 0] {
        let seconds = tick as f32 / 4.;
        let camera = motion.camera_at(0, seconds).unwrap();
        let expected = base.orbit(TAU * (tick % 8) as f32 / 8., 0.);
        assert!(camera.eye.abs_diff_eq(expected.eye, 1e-4));
        assert!(camera.target.abs_diff_eq((lo + hi) * 0.5, 1e-4));
        assert_eq!(camera.projection, first.projection);
        model.try_pose(seconds).unwrap();
        assert_eq!(model.cameras[0].camera, camera);
        let part = &model.scene.instances[0];
        assert_eq!(part.transform, Mat4::IDENTITY);
        assert_eq!(part.mesh.positions(), source.instances[0].mesh.positions());
        assert_eq!(part.mesh.indices(), source.instances[0].mesh.indices());
    }
    assert_eq!(fs::read_to_string(input).unwrap(), OBJ);
}

#[test]
fn too_few_orbit_keys_and_step_settings_on_obj_fail_without_output() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("part.obj"), OBJ).unwrap();
    for (options, message) in [
        (
            &["--bake-motion", "--frames", "2"][..],
            "at least three frames",
        ),
        (&["--step-angle", "20"][..], "STEP options require"),
        (&["--step-deflection", "0.1"][..], "STEP options require"),
        (&["--step-y-up"][..], "STEP options require"),
    ] {
        let mut args = vec!["part.obj", "-o", "invalid.glb"];
        args.extend_from_slice(options);
        let result = run(dir.path(), &args);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && stderr.contains(message),
            "{stderr}"
        );
        assert!(!dir.path().join("invalid.glb").exists());
    }
}

#[test]
#[ignore = "requires Python with cadquery-ocp"]
fn step_coupling_cli_bakes_one_camera_and_fifteen_occurrences() {
    let dir = tempfile::tempdir().unwrap();
    let python = import::step::StepOptions::default().python;
    let generate = Command::new(python)
        .args(["-I", "-B"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("integration/step_coupling.py"))
        .arg(dir.path().join("coupling.step"))
        .output()
        .unwrap();
    assert!(
        generate.status.success(),
        "{}",
        String::from_utf8_lossy(&generate.stderr)
    );
    let output = run(
        dir.path(),
        &[
            "coupling.step",
            "--step-angle",
            "18",
            "--step-deflection",
            "0.15",
            "--bake-motion",
            "--frames",
            "8",
            "--fps",
            "4",
            "-o",
            "orbit.glb",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let model = GltfOptions {
        scene: None,
        clip: Some(0),
    }
    .load(dir.path().join("orbit.glb"))
    .unwrap();
    assert_eq!(model.cameras.len(), 1);
    assert_eq!(model.scene.instances.len(), 15);
    let clip = model.motion.unwrap();
    assert_eq!(
        clip.camera_at(0, 0.).unwrap(),
        clip.camera_at(0, 2.).unwrap()
    );
    let (lo, hi) = model.scene.bounds().unwrap();
    assert!((lo.y + 41.).abs() < 1e-3 && (hi.y - 63.9).abs() < 1e-3);
}

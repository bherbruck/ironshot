#![cfg(feature = "cli")]

use ironshot::{
    Camera, DirectionalLight, Instance, Material, Projection, Scene, export, geometry,
    glam::{Mat4, Vec3},
    import::GltfCamera,
};
use std::{fs, path::Path, process::Command};

fn command(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ironshot"));
    cmd.current_dir(dir);
    cmd
}

#[test]
fn caustic_checks_run_before_gpu_initialization_or_file_output() {
    let dir = tempfile::tempdir().unwrap();
    let reject = |args: &[&str], expected: &str| {
        let output = command(dir.path()).args(args).output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(expected),
            "{args:?}: {error}"
        );
    };
    for photons in ["0", "10000001"] {
        reject(&["--trace", "1", "--caustics", photons], "--caustics");
    }
    reject(&["--gpu", "--caustics", "1"], "positive --trace");
    reject(&["--trace", "1", "--caustic-radius", "1"], "--caustics");
    for radius in ["0", "NaN", "inf", "1e-25", "1e25"] {
        reject(
            &[
                "--gpu",
                "--trace",
                "1",
                "--caustics",
                "1",
                "--caustic-radius",
                radius,
            ],
            "--caustic-radius",
        );
    }
    for file in ["scene.blend", "scene.glb", "audio.wav"] {
        reject(
            &["--gpu", "--trace", "1", "--caustics", "1", "-o", file],
            "requires rendered output",
        );
    }
    reject(&["--gpu", "--cycles", "--caustics", "1"], "--cycles");
    reject(&["in.blend", "--caustics", "1"], "unsupported for .blend");
    reject(
        &["--gpu", "--trace", "1", "--caustics", "1048577"],
        "1048576",
    );
    // The GPU limit doesn't apply to CPU jobs. Both checks reach backend-independent
    // validation without launching photons or requiring an adapter.
    reject(
        &["--trace", "1", "--caustics", "10000000", "--zoom", "0"],
        "zoom must be positive",
    );
    reject(
        &[
            "--gpu",
            "--trace",
            "1",
            "--guide",
            "64",
            "--caustics",
            "1048576",
            "--adaptive",
        ],
        "GPU adaptive sampling",
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

// View a patch of a receiver from the side, beneath a pane of glass. The
// directional light is blocked unless the photon pass crosses both interfaces.
fn receiver(dir: &Path) {
    let mut scene = Scene::default();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.lights = vec![DirectionalLight::new(Vec3::Z, Vec3::ONE)];
    scene.push(
        Instance::new(
            geometry::cuboid(Vec3::new(6., 6., 0.1)).unwrap(),
            Material {
                albedo: Vec3::ONE,
                roughness: 1.,
                ..Default::default()
            },
        )
        .with_transform(Mat4::from_translation(-0.05 * Vec3::Z)),
    );
    scene.push(
        Instance::new(
            geometry::cuboid(Vec3::new(2., 2., 0.5)).unwrap(),
            Material {
                roughness: 0.,
                ..Material::glass()
            },
        )
        .with_transform(Mat4::from_translation(1.5 * Vec3::Z)),
    );
    let view = GltfCamera {
        camera: Camera {
            eye: Vec3::new(4., 0., 0.8),
            projection: Projection::Orthographic { height: 0.2 },
            ..Default::default()
        },
        aspect_ratio: Some(1.),
        name: None,
    };
    fs::write(
        dir.join("pane.glb"),
        export::glb_with_cameras(&scene, &[view]).unwrap(),
    )
    .unwrap();
    fs::write(
        dir.join("film.json"),
        r#"{"tracks":[[{"start":0,"end":1,"input":"pane.glb","gltf_camera":0}]]}"#,
    )
    .unwrap();
}

fn brightness(dir: &Path, args: &[&str], name: &str) -> f32 {
    let output = command(dir)
        .args(args)
        .args([
            "--trace",
            "1",
            "--bounces",
            "0",
            "--width",
            "16",
            "--height",
            "16",
            "-o",
            name,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    mean_rgb(&dir.join(name))
}

fn mean_rgb(path: &Path) -> f32 {
    let image = image::open(path).unwrap().into_rgb8();
    image.as_raw().iter().map(|&x| f32::from(x)).sum::<f32>() / image.len() as f32
}

#[test]
fn project_and_still_photon_gathering_does_not_require_indirect_camera_bounces() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    receiver(dir);
    let direct = brightness(dir, &["pane.glb", "--gltf-camera", "0"], "direct.png");
    let focused = brightness(
        dir,
        &[
            "project",
            "still",
            "film.json",
            "--caustics",
            "8192",
            "--caustic-radius",
            "0.25",
        ],
        "focused.png",
    );
    let broad = brightness(
        dir,
        &[
            "project",
            "render",
            "film.json",
            "--caustics",
            "8192",
            "--caustic-radius",
            "20",
        ],
        "broad.png",
    );
    assert!(
        focused > direct + 20. && focused > broad + 20.,
        "{focused} {direct} {broad}"
    );
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a GPU"]
fn gpu_caustics_reach_the_receiver() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    receiver(dir);
    let direct = brightness(
        dir,
        &["--gpu", "pane.glb", "--gltf-camera", "0"],
        "direct.png",
    );
    let lit = brightness(
        dir,
        &[
            "--gpu",
            "pane.glb",
            "--gltf-camera",
            "0",
            "--caustics",
            "8192",
            "--caustic-radius",
            "0.25",
        ],
        "lit.png",
    );
    assert!(lit > direct + 20., "{lit} {direct}");
}

#[test]
fn native_shot_budgets_are_validated_even_during_project_inspection() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let write = |fields: &str| {
        fs::write(
            dir.join("film.json"),
            format!(r#"{{"tracks":[[{{"start":0,"end":1,{fields}}}]]}}"#),
        )
        .unwrap();
    };
    for fields in [
        r#""caustics":null"#,
        r#""caustics":1.5"#,
        r#""caustics":-1"#,
        r#""caustics":10000001"#,
        r#""caustic_radius":0.1"#,
        r#""caustics":0,"caustic_radius":0.1"#,
        r#""caustics":1,"caustic_radius":null"#,
        r#""caustics":1,"caustic_radius":0"#,
        r#""caustics":1,"caustic_radius":1e-25"#,
        r#""solid":[0,0,0,1],"caustics":0"#,
    ] {
        write(fields);
        let result = command(dir)
            .args(["project", "validate", "film.json"])
            .output()
            .unwrap();
        assert!(!result.status.success(), "{fields}");
    }
    write(r#""caustics":10000000,"caustic_radius":0.125"#);
    let result = command(dir)
        .args(["project", "inspect", "film.json"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let shot = &report["film"]["tracks"][0][0];
    assert_eq!(shot["caustics"], 10_000_000);
    assert_eq!(shot["caustic_radius"], 0.125);
    for (option, error) in [("--gpu", "1048576"), ("--cycles", "Cycles")] {
        let result = command(dir)
            .args(["--project", "film.json", "--trace", "1", option])
            .output()
            .unwrap();
        assert!(
            !result.status.success() && String::from_utf8_lossy(&result.stderr).contains(error)
        );
    }
}

fn shot_switches(gpu: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    receiver(dir);
    fs::write(dir.join("film.json"), r#"{"size":[16,16],"tracks":[[
        {"input":"pane.glb","gltf_camera":0,"start":0,"end":1,"caustics":8192,"caustic_radius":0.25},
        {"input":"pane.glb","gltf_camera":0,"start":1,"end":2,"caustics":0},
        {"input":"pane.glb","gltf_camera":0,"start":2,"end":3},
        {"input":"pane.glb","gltf_camera":0,"start":3,"end":4,"caustics":8192},
        {"input":"pane.glb","gltf_camera":0,"start":4,"end":5}
    ]]}"#).unwrap();
    let mut cmd = command(dir);
    cmd.args([
        "--project",
        "film.json",
        "--trace",
        "1",
        "--bounces",
        "0",
        "--caustics",
        "8192",
        "--caustic-radius",
        "6",
        "-o",
        "frames",
    ]);
    if gpu {
        cmd.arg("--gpu");
    }
    let result = cmd.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let levels = [0, 1, 2, 3, 4].map(|i| mean_rgb(&dir.join(format!("frames/f{i:06}.png"))));
    let [focused, off, inherited, automatic, restored] = levels;
    assert!(inherited > off + 3., "{levels:?}");
    assert!(
        focused > inherited + 20. && automatic > inherited + 20.,
        "{levels:?}"
    );
    assert!((inherited - restored).abs() < 1., "{levels:?}");
    if !gpu {
        let isolated = brightness(
            dir,
            &["project", "still", "film.json", "--at", "3"],
            "isolated.png",
        );
        assert!((automatic - isolated).abs() < 1.);
    }
}

#[test]
fn per_shot_settings_replace_disable_and_restore_the_cli_default() {
    shot_switches(false);
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a GPU"]
fn gpu_shots_reset_the_photon_map_across_cuts() {
    shot_switches(true);
}

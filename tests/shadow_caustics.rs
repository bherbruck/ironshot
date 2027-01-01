#![cfg(all(feature = "cli", not(target_arch = "wasm32")))]

use ironshot::{
    Camera, DirectionalLight, Instance, Material, Projection, Scene,
    cycles::Settings,
    export, geometry,
    glam::{Mat4, Vec3, vec3},
    import::GltfCamera,
    shading::{PunctualLight, Spot},
};
use std::{fs, path::Path, process::Command};

fn cli(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ironshot"));
    command.current_dir(dir);
    command
}

fn run(command: &mut Command) {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{command:?}\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
    );
}

#[test]
fn shadow_caustics_require_cycles_or_editable_blender_output() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let reject = |args: &[&str], expected: &str| {
        let result = cli(dir)
            .args(args)
            .arg("--shadow-caustics")
            .env("IRONSHOT_BLENDER", dir.join("absent"))
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success()
                && error.contains("--shadow-caustics")
                && error.contains(expected),
            "{args:?}: {error}"
        );
    };
    reject(&["--trace", "1", "-o", "cpu.png"], "requires --cycles");
    reject(&["--gpu", "--trace", "1"], "requires --cycles");
    reject(&["--caustics", "2048", "--trace", "1"], "--caustics");
    for file in ["out.glb", "audio.wav"] {
        reject(&["--cycles", "-o", file], "requires rendered output");
    }
    reject(
        &["project", "still", "shot.json", "-o", "still.png"],
        "--cycles",
    );
    reject(
        &["project", "render", "shot.json", "-o", "frames"],
        "--cycles",
    );
    fs::write(dir.join("original.blend"), b"preserve").unwrap();
    reject(
        &["original.blend", "--cycles", "-o", "out.png"],
        "unsupported for .blend input",
    );
    assert_eq!(fs::read(dir.join("original.blend")).unwrap(), b"preserve");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

// Look down at a small patch of receiver entirely in the geometric
// shadow. The orthographic camera fits in the gap under the sphere.
fn lens(dir: &Path) {
    let mut scene = Scene::default();
    scene.push(
        Instance::new(
            geometry::cuboid(vec3(6., 6., 0.1)).unwrap(),
            Material {
                albedo: Vec3::splat(0.8),
                roughness: 1.,
                ..Default::default()
            },
        )
        .with_transform(Mat4::from_translation(-0.05 * Vec3::Z)),
    );
    scene.push(
        Instance::new(
            geometry::sphere(1., 48, 24).unwrap(),
            Material {
                roughness: 0.,
                ..Material::glass()
            },
        )
        .with_transform(Mat4::from_translation(1.5 * Vec3::Z)),
    );
    scene.lighting.lights = vec![DirectionalLight::new(Vec3::Z, Vec3::ONE)];
    scene.lighting.punctual = vec![
        PunctualLight::point(vec3(-0.3, 0., 4.), Vec3::splat(5.)),
        PunctualLight {
            spot: Some(Spot {
                direction: -Vec3::Z,
                inner: 0.3,
                outer: 0.6,
            }),
            ..PunctualLight::point(vec3(0.3, 0., 4.), Vec3::splat(5.))
        },
    ];
    let view = GltfCamera {
        camera: Camera {
            eye: 0.2 * Vec3::Z,
            projection: Projection::Orthographic { height: 0.5 },
            ..Default::default()
        },
        aspect_ratio: Some(1.),
        name: None,
    };
    fs::write(
        dir.join("lens.glb"),
        export::glb_with_cameras(&scene, &[view]).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "requires Blender 4.2+ on PATH or IRONSHOT_BLENDER"]
fn saved_blender_scenes_keep_per_object_and_per_lamp_caustic_flags() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    lens(dir);
    run(cli(dir).args(["lens.glb", "-o", "default.blend"]));
    run(cli(dir).args([
        "lens.glb",
        "--shadow-caustics",
        "--bake-motion",
        "--frames",
        "4",
        "-o",
        "orbit.blend",
    ]));
    run(cli(dir).args([
        "lens.glb",
        "--shadow-caustics",
        "--studio",
        "softbox",
        "-o",
        "studio.blend",
    ]));
    // Read Blender data blocks from disk. Determine the glass independently
    // from mesh dimensions, without assuming an object name or import order.
    fs::write(
        dir.join("verify.py"),
        r#"
import bpy
from pathlib import Path

def check(name, enabled, lamps):
    path = Path(__file__).resolve().with_name(name)
    bpy.ops.wm.open_mainfile(filepath=str(path), load_ui=False, use_scripts=False)
    scene = bpy.context.scene
    assert scene.render.engine == 'CYCLES'
    meshes = sorted((o for o in scene.objects if o.type == 'MESH'), key=lambda o: max(o.dimensions))
    assert len(meshes) == 2, meshes
    lens, base = meshes
    assert max(lens.dimensions) < 3 < max(base.dimensions)
    for obj in meshes:
        flags = (obj.cycles.is_caustics_caster, obj.cycles.is_caustics_receiver)
        assert flags == (enabled and obj == lens, enabled and obj == base), (name, obj.name, flags)
    lights = [o.data for o in scene.objects if o.type == 'LIGHT']
    assert sorted(l.type for l in lights) == lamps, (name, lights)
    for lamp in lights:
        assert lamp.cycles.is_caustics_light == enabled, (name, lamp.name)
    if name == 'orbit.blend':
        assert scene.frame_start == 0 and scene.frame_end == 3
        scene.frame_set(0)
        first = scene.camera.matrix_world.translation.copy()
        scene.frame_set(2)
        assert (scene.camera.matrix_world.translation - first).length > 0.1

check('default.blend', False, ['POINT', 'SPOT', 'SUN'])
check('orbit.blend', True, ['POINT', 'SPOT', 'SUN'])
check('studio.blend', True, ['AREA', 'AREA', 'AREA'])
"#,
    )
    .unwrap();
    run(Command::new(Settings::default().blender)
        .current_dir(dir)
        .args([
            "--background",
            "--factory-startup",
            "--disable-autoexec",
            "--offline-mode",
            "--python-exit-code",
            "1",
            "--python",
            "verify.py",
        ]));
}

#[test]
#[ignore = "requires Blender 4.2+ on PATH or IRONSHOT_BLENDER"]
fn cycles_and_project_still_render_the_same_refractive_shadow() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    lens(dir);
    fs::write(
        dir.join("shot.json"),
        r#"{"size":[24,24],"tracks":[[{"input":"lens.glb","gltf_camera":0,"start":0,"end":1}]]}"#,
    )
    .unwrap();
    let render = |input: &[&str], enabled: bool, name: &str| {
        let mut command = cli(dir);
        command.args(input).args([
            "--width",
            "24",
            "--height",
            "24",
            "--cycles",
            "--trace",
            "16",
            "--bounces",
            "4",
            "-o",
            name,
        ]);
        if enabled {
            command.arg("--shadow-caustics");
        }
        run(&mut command);
        let image = image::open(dir.join(name)).unwrap().into_rgb8();
        assert_eq!(image.dimensions(), (24, 24));
        image.into_raw()
    };
    let input = &["lens.glb", "--gltf-camera", "0"];
    let default = render(input, false, "ordinary.png");
    let enabled = render(input, true, "enabled.png");
    let project = render(&["project", "still", "shot.json"], true, "project.png");
    // Blender versions and sample schedules can change the focal pattern.
    // Check that the switch reaches both render routes without pinning a
    // particular pixel or presuming a brighter result everywhere.
    let difference = |other: &[u8]| {
        enabled
            .iter()
            .zip(other)
            .map(|(a, b)| f64::from(a.abs_diff(*b)))
            .sum::<f64>()
            / enabled.len() as f64
    };
    let effect = difference(&default);
    let mismatch = difference(&project);
    assert!(
        effect > 1. && mismatch < effect * 0.5,
        "effect {effect}, project mismatch {mismatch}"
    );
}

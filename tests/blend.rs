#![cfg(all(feature = "cli", not(target_arch = "wasm32")))]

use std::{fs, path::Path, process::Command};

fn render(input: &Path, output: &Path, extra: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ironshot"));
    cmd.arg(input).arg("-o").arg(output).args(extra);
    cmd
}

#[test]
fn rejects_incompatible_options_before_starting_blender() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("model.blend");
    let out = root.path().join("out.png");
    fs::write(&path, b"input").unwrap();
    fs::write(&out, b"keep").unwrap();
    for option in ["--ortho", "--ground", "--temporal"] {
        let result = render(&path, &out, &[option])
            .env("IRONSHOT_BLENDER", root.path().join("absent"))
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && error.contains(option),
            "{error}"
        );
    }
    let result = render(&path, &path, &[])
        .env("IRONSHOT_BLENDER", root.path().join("absent"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read(path).unwrap(), b"input");
    assert_eq!(fs::read(out).unwrap(), b"keep");
}

#[test]
#[ignore = "requires local Blender 4.2+ on PATH or IRONSHOT_BLENDER"]
fn native_scene_preserves_animated_nodes_and_timeline() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let scene = dir.join("native test.blend");
    let setup = dir.join("create.py");
    // Author a tiny, trusted fixture with animated shader inputs. File Output
    // would normally write a second image and the startup text would alter
    // the resolution if script auto-execution were enabled.
    fs::write(
        &setup,
        r#"
import bpy, sys
from pathlib import Path
dest = Path(sys.argv[-1])
s = bpy.context.scene
s.render.engine = 'CYCLES'
s.cycles.device = 'CPU'
s.cycles.samples = 1
s.cycles.use_denoising = False
s.frame_start, s.frame_end, s.frame_step = 7, 9, 2
s.render.resolution_x, s.render.resolution_y = 128, 96
s.render.resolution_percentage = 50
s.view_settings.view_transform = 'Standard'
mat = bpy.data.materials.new('Animated emission')
mat.use_nodes = True
tree = mat.node_tree
tree.nodes.clear()
node = tree.nodes.new('ShaderNodeEmission')
tree.links.new(node.outputs[0], tree.nodes.new('ShaderNodeOutputMaterial').inputs[0])
node.inputs[1].default_value = 3
for i, rgba in [(7,(1,0,0,1)),(9,(0,1,0,1))]:
    node.inputs[0].default_value = rgba
    node.inputs[0].keyframe_insert('default_value',frame=i)
cube = bpy.data.objects['Cube']
cube.data.materials.clear()
cube.data.materials.append(mat)
text = bpy.data.texts.new('startup.py')
text.write('import bpy\nbpy.context.scene.render.resolution_x = 300\n')
text.use_module = True
if bpy.app.version < (5,0,0):
    s.use_nodes = True
    output = s.node_tree.nodes.new('CompositorNodeOutputFile')
    output.base_path = str(dest.parent / 'extra')
    layers = s.node_tree.nodes.new('CompositorNodeRLayers')
    s.node_tree.links.new(layers.outputs[0],output.inputs[0])
s.view_layers[0].use_pass_z = True
s.view_layers[0].use_pass_normal = True
s.view_layers[0].use_pass_object_index = True
s.frame_set(8)
bpy.ops.wm.save_as_mainfile(filepath=str(dest))
"#,
    )
    .unwrap();
    let status = Command::new(ironshot::cycles::Settings::default().blender)
        .args([
            "--background",
            "--factory-startup",
            "--disable-autoexec",
            "--offline-mode",
            "--python-exit-code",
            "1",
            "--python",
        ])
        .arg(setup)
        .arg("--")
        .arg(&scene)
        .status()
        .unwrap();
    assert!(status.success());
    let original = fs::read(&scene).unwrap();
    let sequence = dir.join("frames");
    assert!(render(&scene, &sequence, &[]).status().unwrap().success());
    assert_eq!(fs::read_dir(&sequence).unwrap().count(), 2);
    for (index, channel) in [(7, 0), (9, 1)] {
        let img = image::open(sequence.join(format!("f{index:06}.png")))
            .unwrap()
            .into_rgba8();
        assert_eq!(img.dimensions(), (64, 48));
        assert!(img.get_pixel(32, 24)[channel] > 240);
        assert!(img.get_pixel(32, 24)[1 - channel] < 12);
    }
    let exr = dir.join("native.exr");
    assert!(
        render(
            &scene,
            &exr,
            &["--cycles", "--at", "9", "--width", "32", "--trace", "2"]
        )
        .status()
        .unwrap()
        .success()
    );
    let linear = exr::prelude::read_first_rgba_layer_from_file(
        exr,
        |s, _| vec![vec![0.; s.width()]; s.height()],
        |img, p, (_, g, _, _): (f32, f32, f32, f32)| img[p.y()][p.x()] = g,
    )
    .unwrap();
    assert_eq!(linear.layer_data.size.width(), 32);
    assert_eq!(linear.layer_data.size.height(), 24);
    assert!(linear.layer_data.channel_data.pixels[12][16] > 2.9);
    let passes = dir.join("layers.exr");
    assert!(
        render(&scene, &passes, &["--multilayer", "--at", "9"])
            .status()
            .unwrap()
            .success()
    );
    let metadata = exr::prelude::MetaData::read_from_file(&passes, false).unwrap();
    let channels: Vec<_> = metadata
        .headers
        .iter()
        .flat_map(|header| &header.channels.list)
        .map(|c| c.name.to_string())
        .collect();
    for pass in [".Combined.R", ".Depth.Z", ".Normal.X", ".IndexOB.X"] {
        assert!(
            channels.iter().any(|s| s.ends_with(pass)),
            "{pass} absent from {channels:?}"
        );
    }
    let linear_frames = dir.join("linear");
    assert!(
        render(&scene, &linear_frames, &["--exr-sequence", "--frames", "1"])
            .status()
            .unwrap()
            .success()
    );
    assert!(linear_frames.join("f000007.exr").is_file());
    assert_eq!(fs::read_dir(&linear_frames).unwrap().count(), 1);

    let png = dir.join("seek.png");
    assert!(
        render(&scene, &png, &["--at", "9", "--transparent"])
            .status()
            .unwrap()
            .success()
    );
    let image = image::open(&png).unwrap().into_rgba8();
    assert_eq!(image.get_pixel(0, 0)[3], 0);
    assert!(image.get_pixel(32, 24)[1] > 240);

    let movie = dir.join("native.gif");
    assert!(
        render(&scene, &movie, &["--fps", "12", "--frames", "2"])
            .status()
            .unwrap()
            .success()
    );
    assert!(fs::read(movie).unwrap().starts_with(b"GIF"));
    assert_eq!(fs::read(&scene).unwrap(), original);
    assert!(!dir.join("extra").exists());
}

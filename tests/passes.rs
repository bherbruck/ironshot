use ironshot::{
    Camera, Instance, Material, Mesh, Projection, Scene, geometry,
    glam::{Mat4, Vec2, Vec3, vec3},
    trace::passes::{Passes, View},
};
fn camera() -> Camera {
    Camera {
        eye: Vec3::Z * 10.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 6. },
        ..Default::default()
    }
}
fn cube(position: Vec3) -> Scene {
    let mut scene = Scene::default();
    scene.push(
        Instance::new(
            geometry::cuboid(Vec3::splat(2.)).unwrap(),
            Material::default(),
        )
        .with_transform(Mat4::from_translation(position)),
    );
    scene
}
#[test]
fn resolved_passes_validate_gpu_data_before_export() {
    use ironshot::trace::passes::{Coverage, MaterialIds, Surface};
    let ids = MaterialIds::from_scene(&cube(Vec3::ZERO));
    let sample = Surface {
        part: 1,
        depth: 3.,
        ..Default::default()
    };
    let mut full = Coverage::default();
    full.0[0] = (1, 1.);
    let mut missing = full;
    missing.0[0].0 = 2;
    let build = |size, samples, object, material| {
        Passes::from_surfaces(size, samples, vec![object], vec![material], &ids)
    };
    let valid = build([1, 1], vec![sample], full, full).unwrap();
    assert_eq!(valid.surfaces()[0].depth, 3.);
    assert!(build([u32::MAX, 2], vec![], full, full).is_err());
    assert!(build([1, 1], vec![], full, full).is_err());
    assert!(
        build(
            [1, 1],
            vec![Surface {
                depth: f32::NAN,
                ..sample
            }],
            full,
            full
        )
        .is_err()
    );
    assert!(build([1, 1], vec![Surface { part: 2, ..sample }], full, full).is_err());
    assert!(build([1, 1], vec![sample], missing, full).is_err());
    assert!(build([1, 1], vec![sample], full, missing).is_err());
}
#[test]
fn material_mattes_reduce_after_merging_all_contributing_objects() {
    use ironshot::trace::passes::{Coverage, MaterialIds};
    let camera = camera();
    let mut scene = cube(Vec3::ZERO);
    for _ in 1..9 {
        scene.push(scene.instances[0].clone());
    }
    let mut ids = MaterialIds::from_scene(&scene);
    assert_eq!(ids.get(9), 1);
    for i in 1..=6 {
        ids.assign(i, i + 10).unwrap();
    }
    assert!(ids.assign(0, 10).is_err());
    assert!(ids.assign(9, 0).is_err());
    let poses: Vec<_> = (1..=9)
        .map(|part| {
            let mut pose = scene.clone();
            for instance in &mut pose.instances {
                instance.visible = instance.id == part;
            }
            pose
        })
        .collect();
    let views: Vec<_> = poses
        .iter()
        .enumerate()
        .map(|(i, p)| (View::new(p, &camera), if i < 6 { 2. } else { 1. }))
        .collect();
    let center = View::new(&poses[0], &camera);
    let passes =
        Passes::render_with_materials([1, 1], center, None, None, &views, 1, &ids).unwrap();
    // The three smallest object weights together form the largest material.
    assert!(
        passes.coverage()[0]
            .0
            .iter()
            .all(|&(id, _)| (1..=6).contains(&id))
    );
    let finish = passes.material_coverage().unwrap()[0];
    assert_eq!(finish.0[0].0, 1);
    assert!((finish.0[0].1 - 0.2).abs() < 1e-6);
    let rebuilt = |matte| {
        Passes::from_coverage(
            [1, 1],
            center,
            None,
            None,
            passes.coverage().to_vec(),
            matte,
            &ids,
        )
    };
    let replay = rebuilt(vec![finish]).unwrap();
    assert_eq!(replay.material_coverage().unwrap()[0].0, finish.0);
    assert_eq!(replay.surfaces()[0].part, 1);
    assert!(rebuilt(vec![]).is_err());
    let mut bad = Coverage::default();
    bad.0[0] = (1, f32::NAN);
    assert!(rebuilt(vec![bad]).is_err());
    bad.0[0] = (1, 0.5);
    bad.0[1] = (1, 0.25);
    assert!(rebuilt(vec![bad]).is_err());
    assert!(
        Passes::render_with_materials(
            [1, 1],
            center,
            None,
            None,
            &views,
            1,
            &MaterialIds::from_scene(poses.first().unwrap())
        )
        .is_ok()
    );
    assert!(
        Passes::render_with_materials(
            [1, 1],
            center,
            None,
            None,
            &views,
            1,
            &MaterialIds::default()
        )
        .is_err()
    );
}

#[test]
fn shared_sampler_identity_is_stable_across_instance_order() {
    use ironshot::{
        texture::{Texture, TextureMap, TextureSet},
        trace::passes::MaterialIds,
    };
    let mut scene = cube(Vec3::ZERO);
    let mut map = TextureMap::new(Texture::from_rgba8(1, 1, vec![0, 31, 12, 255]).unwrap());
    for i in 0..3 {
        if i == 2 {
            map.transform.translation.x = 0.5;
        }
        scene.push(scene.instances[0].clone().with_textures(TextureSet {
            base_color: Some(map.clone()),
            ..Default::default()
        }));
    }
    scene.instances.reverse();
    let ids = MaterialIds::from_scene(&scene);
    assert_eq!([1, 2, 3, 4].map(|part| ids.get(part)), [1, 2, 2, 4]);
}

#[test]
fn deformation_and_camera_motion_follow_the_same_surface() {
    let camera = camera();
    let mut scene = Scene::default();
    let tri = |x: f32| {
        Mesh::new(
            vec![vec3(-1., -1., 0.), vec3(1., -1., 0.), vec3(x, 1., 0.)],
            vec![[0, 1, 2]],
        )
        .unwrap()
        .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::Y])
        .unwrap()
        .with_faces(vec![712])
        .unwrap()
    };
    scene.push(Instance::new(tri(0.), Material::default()));
    let mut next = scene.clone();
    next.instances[0].mesh = tri(0.8).into();
    let earlier = Camera {
        eye: camera.eye + Vec3::X,
        target: camera.target + Vec3::X,
        ..camera
    };
    let passes = Passes::render(
        [61, 61],
        View::new(&scene, &camera),
        Some(View::new(&scene, &earlier)),
        Some(View::new(&next, &camera)),
        &[],
        1,
    )
    .unwrap();
    let p = passes.surfaces()[30 * 61 + 30];
    assert_eq!((p.face, p.part, p.valid), (712, 1, [true, true]));
    assert!(p.uv.abs_diff_eq(Vec2::new(0.25, 0.5), 1e-5));
    assert!(p.normal.abs_diff_eq(Vec3::Z, 1e-6));
    assert!((p.previous.x + 61. / 6.).abs() < 1e-4);
    assert!((p.next.x - 0.4 * 61. / 6.).abs() < 1e-4);
    assert!(p.position.length() < 1e-5);
}

#[test]
fn shutter_integrates_occlusion_and_respects_instance_ids() {
    let camera = camera();
    let mut scene = cube(Vec3::ZERO);
    scene.push(
        Instance::new(geometry::cuboid(Vec3::ONE).unwrap(), Material::default())
            .with_transform(Mat4::from_translation(2. * Vec3::Z)),
    );
    let mut before = scene.clone();
    before.instances[1].visible = false;
    before.instances.reverse();
    let view = View::new(&scene, &camera);
    let taps = [(View::new(&before, &camera), 3.), (view, 1.)];
    let passes = Passes::render([65, 49], view, None, None, &taps, 16).unwrap();
    let i = 24 * 65 + 32;
    assert_eq!(passes.surfaces()[i].part, 2);
    assert_eq!(&passes.coverage()[i].0[..2], &[(1, 0.75), (2, 0.25)]);
    assert!(
        passes
            .coverage()
            .iter()
            .any(|p| p.0[0].1 > 0. && p.0[0].1 < 0.7)
    );
    assert!(
        passes
            .coverage()
            .iter()
            .all(|p| p.0.iter().map(|e| e.1).sum::<f32>() <= 1.0001)
    );
    assert!(Passes::render([65, 49], view, None, None, &[(view, 0.)], 1).is_err());
    assert!(Passes::render([0, 1], view, None, None, &[], 1).is_err());
}

#[cfg(feature = "cycles")]
#[test]
fn matched_blender_vector_and_cryptomatte() {
    use exr::prelude::{AttributeValue, FlatSamples, read_first_flat_layer_from_file};
    use ironshot::{Frame, Rasterizer, trace::passes::Multilayer};
    let c = camera();
    let (a, b, d) = (
        cube(vec3(-0.5, -0.25, 0.)),
        cube(Vec3::ZERO),
        cube(vec3(0.75, 0.5, 0.)),
    );
    let ids = ironshot::trace::passes::MaterialIds::from_scene(&b);
    let passes = Passes::render_with_materials(
        [64, 48],
        View::new(&b, &c),
        Some(View::new(&a, &c)),
        Some(View::new(&d, &c)),
        &[],
        16,
        &ids,
    )
    .unwrap();
    let mut frame = Frame::new(64, 48).unwrap();
    frame.enable_linear();
    Rasterizer::default().render(&b, &c, &mut frame);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cube.exr");
    let mut out = Multilayer::new(&frame, &passes).unwrap();
    out.name(1, "Cube").unwrap();
    out.material_name(1, "Material").unwrap();
    assert!(out.material_name(0, "Reserved").is_err());
    assert!(out.value("IndexMA", |_| 1.).is_err());
    out.value("Mask", |p| if p.part == 1 { 0.75 } else { 0. })
        .unwrap();
    out.color("Tint", |p| p.normal.abs()).unwrap();
    assert!(out.value("Mask", |_| 1.).is_err());
    assert!(out.value("Combined", |_| 1.).is_err());
    out.write(&path).unwrap();
    let image = read_first_flat_layer_from_file(&path).unwrap();
    let pixel = |name: &str| {
        let channel = image
            .layer_data
            .channel_data
            .list
            .iter()
            .find(|ch| ch.name.to_string() == format!("ViewLayer.{name}"))
            .unwrap();
        let FlatSamples::F32(samples) = &channel.sample_data else {
            panic!()
        };
        samples[24 * 64 + 32]
    };
    // Blender horizontal orthographic width 8, camera Z=10.
    for (axis, want) in ["X", "Y", "Z", "W"].into_iter().zip([-4., -2., -6., -4.]) {
        assert!((pixel(&format!("Vector.{axis}")) - want).abs() < 1e-4);
    }
    assert_eq!(pixel("CryptoObject00.r").to_bits(), 0xa8fce865);
    assert_eq!(pixel("CryptoObject00.g"), 1.);
    assert_eq!(pixel("CryptoMaterial00.r").to_bits(), 0x3913209d);
    assert_eq!(pixel("CryptoMaterial00.g"), 1.);
    assert_eq!(pixel("IndexMA.X"), 1.);
    assert_eq!(pixel("Tint.B"), 1.);
    assert_eq!(pixel("Mask.X"), 0.75);
    assert_eq!(pixel("Position.Z"), 1.);
    let manifest = image
        .layer_data
        .attributes
        .other
        .iter()
        .chain(&image.attributes.other)
        .find(|(key, _)| *key == "cryptomatte/542cafa/manifest")
        .unwrap()
        .1;
    assert!(matches!(manifest,AttributeValue::Text(s) if s==r#"{"Cube":"a8fce865"}"#));
}

#[cfg(all(feature = "cli", not(target_arch = "wasm32")))]
#[test]
#[ignore = "requires Blender 4.2+ with Cycles"]
fn blender_extracts_animated_object_from_native_exr() {
    use std::{fs, process::Command};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("layers.exr");
    let rendered = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .args([
            "--width",
            "320",
            "--height",
            "180",
            "--at",
            "19",
            "--shutter",
            "4",
            "--multilayer",
            "-o",
        ])
        .arg(&file)
        .status()
        .unwrap();
    assert!(rendered.success());
    let script = dir.path().join("mask.py");
    fs::write(
        &script,
        r#"import bpy,os,sys
f=os.path.abspath(sys.argv[sys.argv.index("--")+1])
img=bpy.data.images.load(f,check_existing=False)
scene=bpy.context.scene
scene.use_nodes=True
t=scene.node_tree
t.nodes.clear()
n=t.nodes.new("CompositorNodeImage")
n.image=img
for name in ["Combined","Normal","UV","Vector","CryptoObject00","CryptoObject02","CryptoMaterial00","CryptoMaterial02","Position"]:
    assert name in n.outputs, name
crypt=t.nodes.new("CompositorNodeCryptomatteV2")
crypt.source="IMAGE"
crypt.image=img
crypt.layer_name="ViewLayer.CryptoObject"
crypt.matte_id="Part.1"
scene.render.engine="CYCLES"
scene.cycles.samples=1
scene.render.resolution_percentage=100
scene.render.resolution_x=320
scene.render.resolution_y=180
t.links.new(n.outputs["Combined"],crypt.inputs["Image"])
scene.view_settings.view_transform="Raw"
scene.render.dither_intensity=0
out=t.nodes.new("CompositorNodeComposite")
t.links.new(crypt.outputs["Matte"],out.inputs[0])
scene.render.image_settings.file_format="PNG"
scene.render.filepath=f+".mask.png"
bpy.ops.render.render(write_still=True)
crypt.layer_name="ViewLayer.CryptoMaterial"
crypt.matte_id="Material.1"
scene.render.filepath=f+".finish.png"
bpy.ops.render.render(write_still=True)

"#,
    )
    .unwrap();
    let result =
        Command::new(std::env::var_os("IRONSHOT_BLENDER").unwrap_or_else(|| "blender".into()))
            .args([
                "-b",
                "-t",
                "2",
                "--factory-startup",
                "--disable-autoexec",
                "--python-exit-code",
                "4",
                "--python",
            ])
            .arg(script)
            .arg("--")
            .arg(&file)
            .output()
            .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    let finish = image::open(dir.path().join("layers.exr.finish.png"))
        .unwrap()
        .into_luma8()
        .into_raw();
    let data = image::open(dir.path().join("layers.exr.mask.png"))
        .unwrap()
        .into_luma8()
        .into_raw();
    assert!(
        finish
            .iter()
            .zip(&data)
            .all(|(&m, &o)| m.saturating_add(1) >= o)
    );
    assert!(finish.contains(&0) && finish.contains(&255));
    assert!(finish.iter().any(|&x| (2..=253).contains(&x)));
    assert!(data.iter().filter(|&&x| x == 255).count() > 1000);
    assert!(data.iter().filter(|&&x| x == 0).count() > 40000);
    assert!(data.iter().any(|&x| (2..=253).contains(&x)));
}

#[cfg(feature = "cli")]
#[test]
fn multilayer_plates_read_combined_color_and_scalar_planes() {
    use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
    use std::{fs, process::Command};
    let root = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_ironshot"))
            .current_dir(root.path())
            .args(["--width", "80", "--height", "60"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    let plane = |name: &str, field: &str| {
        let image = read_first_flat_layer_from_file(root.path().join(name)).unwrap();
        let data = image
            .layer_data
            .channel_data
            .list
            .into_iter()
            .find(|c| c.name == *field)
            .unwrap()
            .sample_data;
        let FlatSamples::F32(data) = data else {
            panic!()
        };
        data
    };
    run(&[
        "--at",
        "12",
        "--multilayer",
        "--matte-samples",
        "4",
        "-o",
        "base.exr",
    ]);
    for (pass, channel) in [
        (None, "ViewLayer.Combined.R"),
        (Some("ViewLayer.DiffCol"), "ViewLayer.DiffCol.R"),
        (Some("ViewLayer.Roughness.X"), "ViewLayer.Roughness.X"),
    ] {
        let doc = serde_json::json!({"tracks":[[{"start":0,"end":1,"plate":"base.exr","exr_pass":pass}]]});
        fs::write(root.path().join("edit.json"), doc.to_string()).unwrap();
        run(&["--project", "edit.json", "-o", "result.exr"]);
        let data = plane("base.exr", channel);
        assert!(data.iter().any(|&x| x > 0.01));
        let actual = plane("result.exr", "R");
        let error = data
            .iter()
            .zip(actual)
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(error < 0.0001, "{channel} error {error}");
    }
}

#[cfg(feature = "cli")]
#[test]
fn reconstruct_exposed_and_transparent_lighting_passes() {
    use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
    use ironshot::trace::passes::LightPass;
    let dir = tempfile::tempdir().unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir.path())
        .args([
            "--width",
            "42",
            "--height",
            "32",
            "--trace",
            "4",
            "--studio",
            "strip",
            "--at",
            "17",
            "--multilayer",
            "--lighting-passes",
            "--shutter",
            "3",
            "--transparent",
            "--scale",
            "2",
            "-o",
            "result.exr",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let image = read_first_flat_layer_from_file(dir.path().join("result.exr")).unwrap();
    let data = |key: &str| {
        let name = format!("ViewLayer.{key}");
        let channel = image
            .layer_data
            .channel_data
            .list
            .iter()
            .find(|c| c.name == *name)
            .unwrap();
        let FlatSamples::F32(values) = &channel.sample_data else {
            panic!()
        };
        values
    };
    assert!(data("Combined.A").iter().any(|x| *x > 0. && *x < 1.));
    for c in ["R", "G", "B"] {
        let rgb = data(&format!("Combined.{c}"));
        let parts = LightPass::ALL.map(|p| data(&format!("{}.{c}", p.name())));
        assert!(rgb.iter().any(|x| *x > 0.01));
        for (i, &x) in rgb.iter().enumerate() {
            let sum = parts.iter().map(|s| s[i]).sum::<f32>();
            assert!(
                (sum - x).abs() < 0.0001 * (1. + x.abs()),
                "pixel {i} {c} {x} vs {sum}"
            );
        }
    }
}

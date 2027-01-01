use crate::import::{gltf_animated, gltf_scene};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use glam::{Mat4, Vec3};
use std::sync::Arc;

fn fixture(interpolation: &str, joint: u8) -> String {
    let mut bin = Vec::new();
    let floats = |bin: &mut Vec<u8>, values: &[f32]| {
        bin.extend(values.iter().copied().flat_map(f32::to_le_bytes))
    };
    floats(&mut bin, &[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
    bin.extend([0, 0, 0, 0, joint, 0, 0, 0, 0, 1, 0, 0]);
    bin.extend([255, 0, 0, 0, 255, 0, 0, 0, 127, 128, 0, 0]);
    for delta in [-Vec3::X, -Vec3::X - Vec3::Y] {
        floats(&mut bin, &Mat4::from_translation(delta).to_cols_array());
    }
    floats(&mut bin, &[1., 0., 0.].repeat(3));
    floats(&mut bin, &[0., 2., 0.].repeat(3));
    floats(&mut bin, &[0., 2.]);
    floats(&mut bin, &[0., 1., 0., 0., 5., 0.]);
    assert_eq!(bin.len(), 292);
    let weights = if interpolation == "CUBICSPLINE" {
        vec![0., 0., 0., 0., 4., 8., 0., 0., 0., 0., 0., 0.]
    } else {
        vec![0., 0., 1., 2.]
    };
    floats(&mut bin, &weights);
    r#"{
        "asset":{"version":"2.0"},
        "buffers":[{"byteLength":SIZE,"uri":"data:application/octet-stream;base64,DATA"}],
        "bufferViews":[{"buffer":0,"byteLength":SIZE}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3,"min":[0,0,0],"max":[1,1,0]},
            {"bufferView":0,"byteOffset":36,"componentType":5121,"type":"VEC4","count":3},
            {"bufferView":0,"byteOffset":48,"componentType":5121,"type":"VEC4","count":3,"normalized":true},
            {"bufferView":0,"byteOffset":60,"componentType":5126,"type":"MAT4","count":2},
            {"bufferView":0,"byteOffset":188,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":0,"byteOffset":224,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":0,"byteOffset":260,"componentType":5126,"type":"SCALAR","count":2,"min":[0],"max":[2]},
            {"bufferView":0,"byteOffset":268,"componentType":5126,"type":"VEC3","count":2},
            {"bufferView":0,"byteOffset":292,"componentType":5126,"type":"SCALAR","count":COUNT}
        ],
        "meshes":[{"weights":[0.5,0],"primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2},
            "targets":[{"POSITION":4},{"POSITION":5}]}]}],
        "skins":[{"joints":[1,2],"inverseBindMatrices":3}],
        "nodes":[{"mesh":0,"translation":[35,0,0],"skin":0,"weights":[0.25,0]},
            {"children":[2],"translation":[1,0,0]},{"translation":[0,1,0]}],
        "scenes":[{"nodes":[0,1]}],
        "animations":[{"samplers":[{"input":6,"output":7},{"input":6,"output":8,"interpolation":"MODE"}],
             "channels":[{"sampler":0,"target":{"node":2,"path":"translation"}},
             {"sampler":1,"target":{"node":0,"path":"weights"}}]}]
    }"#.replace("SIZE",&bin.len().to_string()).replace("COUNT",&weights.len().to_string()).replace("MODE",interpolation).replace("DATA",&STANDARD.encode(bin))
}

#[test]
fn sparse_delta_only_changes_selected_vertices() {
    // Reuse byte 40 (the second vertex's joint index, 1) as a sparse index.
    let source=fixture("LINEAR",1).replace(
        r#""bufferView":0,"byteOffset":188"#,
        r#""sparse":{"count":1,"indices":{"bufferView":0,"byteOffset":40,"componentType":5121},"values":{"bufferView":0,"byteOffset":188}}"#
    );
    let scene = gltf_scene(source.as_bytes()).unwrap();
    let positions = scene.instances[0].mesh.positions();
    assert_eq!(positions, &[Vec3::ZERO, Vec3::X * 1.25, Vec3::Y]);
    // Byte 48 is 255, outside the three-vertex primitive.
    let invalid = source.replace(r#""byteOffset":40"#, r#""byteOffset":48"#);
    assert!(gltf_scene(invalid.as_bytes()).is_err());
}

#[test]
fn bind_pose_prefers_node_weights_and_skips_mesh_placement() {
    let source = fixture("LINEAR", 1);
    let scene = gltf_scene(source.as_bytes()).unwrap();
    let item = &scene.instances[0];
    assert_eq!(item.transform, Mat4::IDENTITY);
    assert_eq!(item.mesh.positions()[1], Vec3::X * 1.25);
    let mesh_defaults = source.replace(r#","weights":[0.25,0]"#, "");
    let scene = gltf_scene(mesh_defaults.as_bytes()).unwrap();
    assert_eq!(scene.instances[0].mesh.positions()[1], Vec3::X * 1.5);
}

#[test]
fn clip_skin_blends_two_joints_and_rebuilds_from_bind_on_seek() {
    let source = fixture("LINEAR", 1);
    let (mut scene, clip) = gltf_animated(source.as_bytes(), 0).unwrap();
    let bind = scene.instances[0].mesh.clone();
    clip.try_pose(&mut scene, 1.).unwrap();
    let mesh = scene.instances[0].mesh.clone();
    assert!(!Arc::ptr_eq(&bind, &mesh));
    assert_eq!(mesh.positions()[0], Vec3::new(0.5, 2., 0.));
    assert_eq!(mesh.positions()[1], Vec3::new(1.5, 4., 0.));
    assert!(mesh.positions()[2].abs_diff_eq(Vec3::new(0.5, 3. + 2. * 128. / 255., 0.), 1e-5));
    clip.try_pose(&mut scene, 2.).unwrap();
    assert_eq!(
        scene.instances[0].mesh.positions()[1],
        Vec3::new(2., 8., 0.)
    );
    clip.try_pose(&mut scene, 1.).unwrap();
    assert_eq!(scene.instances[0].mesh.positions(), mesh.positions());
    assert_eq!(bind.positions()[0], Vec3::X * 0.25);
}

#[test]
fn step_and_cubic_weight_groups_use_the_full_target_stride() {
    for (mode, expected) in [("STEP", Vec3::ZERO), ("CUBICSPLINE", Vec3::new(1., 4., 0.))] {
        let source = fixture(mode, 1).replace(r#","skin":0"#, "");
        let (mut scene, clip) = gltf_animated(source.as_bytes(), 0).unwrap();
        clip.try_pose(&mut scene, 1.).unwrap();
        assert_eq!(scene.instances[0].mesh.positions()[0], expected);
        assert_eq!(scene.instances[0].transform.w_axis.x, 35.);
    }
}

#[test]
fn rejects_missing_joints_bad_counts_and_invalid_skin_streams() {
    let source = fixture("LINEAR", 1);
    for bad in [
        fixture("LINEAR", 2),
        source.replace(r#""nodes":[0,1]"#, r#""nodes":[0]"#),
        source.replace("WEIGHTS_0", "WEIGHTS_1"),
        source.replace("MAT4", "VEC4"),
        source.replace(r#""normalized":true"#, r#""normalized":false"#),
        source.replace(r#""weights":[0.25,0]"#, r#""weights":[0.25]"#),
        source.replace(r#""count":4"#, r#""count":3"#),
        source.replace(r#""POSITION":5"#, r#""POSITION":500"#),
    ] {
        assert!(gltf_animated(bad.as_bytes(), 0).is_err());
    }
}

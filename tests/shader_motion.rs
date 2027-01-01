#![cfg(feature = "import")]

use gltf::binary::{Glb, Header};
use ironshot::{
    Instance, Material,
    glam::Vec3,
    import::{GltfOptions, ImportError, gltf_animated},
};
use serde_json::{Value, json};
use std::{f32::consts::FRAC_1_SQRT_2, sync::Arc};

fn options(clip: usize) -> GltfOptions {
    GltfOptions {
        scene: None,
        clip: Some(clip),
    }
}

// The shader lasts beyond its last authored key and the two-second transform.
// LINEAR controls a texture and STEP controls an independent scalar finish.
fn painted(clip: usize) -> Value {
    json!({
        "version":1, "size":[16,16],
        "nodes":[
            {"op":"uv"},
            {"op":"mapping","vector":{"node":0},"location":[0,0,0]},
            {"op":"value","value":0.2}
        ],
        "outputs":{
            "base_color":{"node":1}, "roughness":{"node":2},
            "anisotropy":0.5,"anisotropy_rotation":0
        },
        "animation":{"clip":clip,"duration":6,"tracks":[
            {"path":"nodes.1.location","interpolation":"LINEAR",
             "keys":[[0,[0,0,0]],[1.25,[0.5,0,0]]]},
            {"path":"nodes.2.value","interpolation":"STEP",
             "keys":[[0,0.2],[0.625,0.8]]}
        ]}
    })
}

// Two instances, one mesh. Optional glTF channels can target either node.
fn asset(shader: Value, edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let q = FRAC_1_SQRT_2;
    let bytes: Vec<_> = [
        0., 0., 0., 1., 0., 0., 0., 1., 0., // positions
        0., 0., 1., 0., 0., 1., // UVs
        0., 2., // seconds
        0., 0., 0., 1., 0., 0., q, q, // quarter turn around Z
        0., 0., 0., 4., 0., 0., // translation
    ]
    .into_iter()
    .flat_map(f32::to_le_bytes)
    .collect();
    let mut doc = json!({
        "asset":{"version":"2.0"},
        "buffers":[{"byteLength":bytes.len()}],
        "bufferViews":[{"buffer":0,"byteLength":bytes.len()}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3,"min":[0,0,0],"max":[1,1,0]},
            {"bufferView":0,"byteOffset":36,"componentType":5126,"type":"VEC2","count":3},
            {"bufferView":0,"byteOffset":60,"componentType":5126,"type":"SCALAR","count":2,"min":[0],"max":[2]},
            {"bufferView":0,"byteOffset":68,"componentType":5126,"type":"VEC4","count":2},
            {"bufferView":0,"byteOffset":100,"componentType":5126,"type":"VEC3","count":2}
        ],
        "materials":[{"extras":{"ironshot_shader":shader}}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1},"material":0}]}],
        "nodes":[{"mesh":0},{"mesh":0,"translation":[0,3,0]}],
        "scenes":[{"nodes":[0,1]}]
    });
    edit(&mut doc);
    Glb {
        header: Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(&doc).unwrap().into(),
        bin: Some(bytes.into()),
    }
    .to_vec()
    .unwrap()
}

fn turn() -> Value {
    json!({
        "samplers":[{"input":2,"output":3}],
        "channels":[{"sampler":0,"target":{"node":0,"path":"rotation"}}]
    })
}

fn sample(part: &Instance) -> Material {
    // UV (0.25, 0.5), away from texture seams. The color is the mapped UV.
    part.surface(0, Vec3::new(0.25, 0.25, 0.5), Vec3::Z).0
}

fn assert_paint(part: &Instance, red: f32, roughness: f32) {
    let m = sample(part);
    assert!(
        m.albedo.abs_diff_eq(Vec3::new(red, 0.5, 0.), 0.01),
        "{:?}",
        m.albedo
    );
    assert!((m.roughness - roughness).abs() < 1e-5, "{}", m.roughness);
}

#[test]
fn shader_only_clip_seeks_by_absolute_time_and_shares_each_bake() {
    let bytes = asset(painted(0), |_| {});
    let (mut scene, motion) = gltf_animated(&bytes, 0).unwrap();
    assert_eq!(motion.duration(), 6.);
    let mut snapshot = scene.clone();
    motion.try_pose(&mut scene, 0.625).unwrap();
    let maps = scene.instances[0].textures.clone().unwrap();
    motion.clone().try_pose(&mut snapshot, 0.625).unwrap();
    for part in scene.instances.iter().chain(&snapshot.instances) {
        assert_paint(part, 0.5, 0.8);
        assert!(Arc::ptr_eq(&maps, part.textures.as_ref().unwrap()));
    }

    motion.try_pose(&mut scene, 6.).unwrap();
    let last = scene.instances[0].textures.clone().unwrap();
    assert!(!Arc::ptr_eq(&maps, &last));
    motion.try_pose(&mut scene, 12.).unwrap();
    assert!(Arc::ptr_eq(
        &last,
        scene.instances[0].textures.as_ref().unwrap()
    ));
    assert_paint(&scene.instances[0], 0.75, 0.8);
    assert_paint(&snapshot.instances[0], 0.5, 0.8);
    for (t, red, roughness) in [(0.3125, 0.375, 0.2), (-1., 0.25, 0.2), (0.625, 0.5, 0.8)] {
        motion.try_pose(&mut scene, t).unwrap();
        assert_paint(&scene.instances[0], red, roughness);
    }
    assert!(matches!(
        gltf_animated(&bytes, 1),
        Err(ImportError::Clip { requested: 1, .. })
    ));
}

#[test]
fn material_tracks_follow_the_selected_clip_and_compose_with_world_motion() {
    let mut shader = painted(1);
    shader["animation"]["tracks"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "path":"outputs.anisotropy_rotation", "keys":[[0,0],[2,0.25]]
        }));
    let bytes = asset(shader, |doc| {
        let slide = json!({
            "samplers":[{"input":2,"output":4}],
            "channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}]
        });
        doc["animations"] = json!([slide, turn()]);
    });
    let mut slide = options(0).from_slice(&bytes).unwrap();
    assert_eq!(slide.motion.as_ref().unwrap().duration(), 2.);
    slide.try_pose(1.).unwrap();
    let first = &slide.scene.instances[0];
    assert_eq!(first.transform.transform_point3(Vec3::ZERO), Vec3::X * 2.);
    assert_paint(first, 0.25, 0.2);

    let mut turn = options(1).from_slice(&bytes).unwrap();
    assert_eq!(turn.motion.as_ref().unwrap().duration(), 6.);
    turn.try_pose(5.).unwrap();
    let parts = &turn.scene.instances;
    assert_paint(&parts[0], 0.75, 0.8);
    // A quarter turn in the shader, plus a quarter turn on the first node.
    assert!(parts[0].material.tangent.abs_diff_eq(-Vec3::X, 1e-5));
    assert!(parts[1].material.tangent.abs_diff_eq(Vec3::Y, 1e-5));
    assert!(Arc::ptr_eq(
        parts[0].textures.as_ref().unwrap(),
        parts[1].textures.as_ref().unwrap()
    ));
}

#[test]
fn material_override_survives_reordering_and_geometry_only_seeks() {
    let bytes = asset(painted(0), |doc| doc["animations"] = json!([turn()]));
    let (mut scene, mut motion) = gltf_animated(&bytes, 0).unwrap();
    let id = scene.instances[0].id;
    motion.set_material_enabled(id, false);
    scene.instances[0].material = Material::default();
    scene.instances[0].textures = None;
    scene.instances.swap(0, 1);
    motion.try_pose(&mut scene, 2.).unwrap();
    let edited = &scene.instances[1];
    assert_eq!(edited.material, Material::default());
    assert!(edited.textures.is_none());
    assert!(
        edited
            .transform
            .transform_vector3(Vec3::X)
            .abs_diff_eq(Vec3::Y, 1e-5)
    );
    assert_paint(&scene.instances[0], 0.75, 0.8);

    motion.set_material_enabled(id, true);
    motion.try_pose(&mut scene, 0.625).unwrap();
    motion.try_pose_geometry(&mut scene, 0.).unwrap();
    assert_eq!(
        scene.instances[1].transform.transform_vector3(Vec3::X),
        Vec3::X
    );
    assert_paint(&scene.instances[1], 0.5, 0.8);
    motion.set_materials_enabled(false);
    motion.try_pose(&mut scene, 2.).unwrap();
    assert_paint(&scene.instances[1], 0.5, 0.8);
    motion.set_materials_enabled(true);
    motion.try_pose(&mut scene, 2.).unwrap();
    assert_paint(&scene.instances[1], 0.75, 0.8);
}

#[test]
fn variant_selection_binds_only_the_selected_finish() {
    let bytes = asset(painted(0), |doc| {
        doc["materials"].as_array_mut().unwrap().push(json!({}));
        doc["extensionsUsed"] = json!(["KHR_materials_variants"]);
        doc["extensions"] = json!({"KHR_materials_variants":{"variants":[{"name":"Paint"}]}});
        let primitive = &mut doc["meshes"][0]["primitives"][0];
        primitive["material"] = json!(1);
        primitive["extensions"] =
            json!({"KHR_materials_variants":{"mappings":[{"material":0,"variants":[0]}]}});
    });
    let mut default = options(0).from_slice(&bytes).unwrap();
    default.try_pose(1.25).unwrap();
    assert!(default.scene.instances[0].textures.is_none());
    let mut selected = options(0).from_slice_variant(&bytes, 0).unwrap();
    selected.try_pose(1.25).unwrap();
    assert_paint(&selected.scene.instances[0], 0.75, 0.8);

    // A viewer may select a captured finish after loading the default scene.
    let (mut all, variants) = options(0).from_slice_variants(&bytes).unwrap();
    variants[0].apply(&mut all.scene).unwrap();
    all.motion
        .as_mut()
        .unwrap()
        .set_material_variant(Some(0))
        .unwrap();
    all.try_pose(0.625).unwrap();
    assert_paint(&all.scene.instances[0], 0.5, 0.8);
    all.try_pose(1.25).unwrap();
    assert_eq!(
        sample(&all.scene.instances[0]),
        sample(&selected.scene.instances[0])
    );
}

#[test]
fn uv_maps_can_appear_and_disappear_after_a_uniform_rest_pose() {
    let mut shader = painted(0);
    shader["nodes"][1]["scale"] = json!([0, 0, 0]);
    shader["animation"]["tracks"][0] = json!({
        "path":"nodes.1.scale", "interpolation":"LINEAR",
        "keys":[[0,[0,0,0]],[1,[1,1,1]]]
    });
    let bytes = asset(shader.clone(), |_| {});
    let mut model = options(0).from_slice(&bytes).unwrap();
    assert!(model.scene.instances[0].textures.is_none());
    model.try_pose(1.).unwrap();
    assert_paint(&model.scene.instances[0], 0.25, 0.8);
    model.try_pose(0.).unwrap();
    assert!(model.scene.instances[0].textures.is_none());
    assert_eq!(model.scene.instances[0].material.albedo, Vec3::ZERO);

    let no_uv = asset(shader, |doc| {
        doc["meshes"][0]["primitives"][0]["attributes"] = json!({"POSITION":0});
    });
    assert!(matches!(
        options(0).from_slice(&no_uv),
        Err(ImportError::MissingUv(0))
    ));
}

#[test]
fn scalar_animation_needs_no_mesh_uv_or_texture_allocation() {
    let shader = json!({
        "version":1,"size":[16,16],"nodes":[{"op":"value","value":0.1}],
        "outputs":{"roughness":{"node":0}},
        "animation":{"clip":0,"duration":1,"tracks":[
            {"path":"nodes.0.value","interpolation":"LINEAR","keys":[[0,0.1],[1,0.9]]}
        ]}
    });
    let bytes = asset(shader, |doc| {
        doc["meshes"][0]["primitives"][0]["attributes"] = json!({"POSITION":0});
    });
    let mut model = options(0).from_slice(&bytes).unwrap();
    model.try_pose(0.5).unwrap();
    for part in &model.scene.instances {
        assert!((part.material.roughness - 0.5).abs() < 1e-5);
        assert!(part.textures.is_none());
    }
}

#[test]
fn invalid_track_targets_and_times_are_reported_with_material_context() {
    for (key, value) in [
        ("path", json!("nodes.1.vector")), // linked socket
        ("path", json!("nodes.9.location")),
        ("keys", json!([[0, [0, 0, 0]], [0, [1, 0, 0]]])),
    ] {
        let mut shader = painted(0);
        shader["animation"]["tracks"][0][key] = value;
        let bytes = asset(shader, |_| {});
        let error = options(0).from_slice(&bytes).unwrap_err();
        assert!(
            matches!(error, ImportError::Shader { material: 0, .. }),
            "{error}"
        );
    }
}

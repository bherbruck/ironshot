#![cfg(feature = "import")]

use gltf::binary::{Glb, Header};
use ironshot::{
    glam::Vec3,
    import::{GltfOptions, ImportError, gltf_scene},
};
use serde_json::{Value, json};
use std::{f32::consts::FRAC_1_SQRT_2, sync::Arc};

fn graph() -> Value {
    json!({
        "version": 1, "size": [32, 32], "nodes": [{"op":"uv"}],
        "outputs": {"base_color": {"node":0}}
    })
}

fn asset(shader: Value, edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let q = FRAC_1_SQRT_2;
    let bytes: Vec<_> = [
        0., 0., 0., 1., 0., 0., 0., 1., 0., // positions
        0., 0., 1., 0., 0., 1., // UVs
        0., 1., // seconds
        0., 0., 0., 1., 0., 0., q, q, // rotate about Z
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
            {"bufferView":0,"byteOffset":60,"componentType":5126,"type":"SCALAR","count":2,"min":[0],"max":[1]},
            {"bufferView":0,"byteOffset":68,"componentType":5126,"type":"VEC4","count":2}
        ],
        "images":[{"uri":"unavailable-fallback.png"}],
        "textures":[{"source":0}],
        "materials":[{"extras":{"ironshot_shader":shader},
            "pbrMetallicRoughness":{"baseColorFactor":[0,0,0,1],"baseColorTexture":{"index":0,"texCoord":7}},
            "normalTexture":{"index":0}
        }],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1},"material":0}]}],
        "nodes":[{"mesh":0},{"mesh":0,"translation":[2,0,0]}],
        "scenes":[{"nodes":[0,1]}],
        "animations":[{"samplers":[{"input":2,"output":3}],
            "channels":[{"sampler":0,"target":{"node":0,"path":"rotation"}}]}]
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

#[test]
fn animated_instances_share_baked_uv_maps_and_rotate_the_brush_axis() {
    let mut shader = graph();
    shader["outputs"]["anisotropy"] = json!(0.4);
    shader["outputs"]["anisotropy_rotation"] = json!(0.25);
    let bytes = asset(shader, |doc| {
        // Also bind a second primitive so the cache must cross mesh bindings.
        let prim = &mut doc["meshes"][0]["primitives"];
        let other = prim[0].clone();
        prim.as_array_mut().unwrap().push(other);
    });
    let mut model = GltfOptions {
        clip: Some(0),
        scene: None,
    }
    .from_slice(&bytes)
    .unwrap();
    let part = &model.scene.instances[0];
    let maps = part.textures.clone().unwrap();
    assert!(maps.normal.is_none());
    assert_eq!(maps.base_color.as_ref().unwrap().texture.width(), 32);
    let (sample, _) = part.surface(0, Vec3::new(0.25, 0.25, 0.5), Vec3::Z);
    assert!((sample.albedo.x - 0.25).abs() < 0.01 && (sample.albedo.y - 0.5).abs() < 0.01);
    assert!(sample.tangent.abs_diff_eq(Vec3::Y, 1e-5));
    model.try_pose(1.).unwrap();
    assert!(
        model.scene.instances[0]
            .material
            .tangent
            .abs_diff_eq(-Vec3::X, 1e-5)
    );
    for instance in &model.scene.instances {
        assert!(Arc::ptr_eq(instance.textures.as_ref().unwrap(), &maps));
    }
}

#[test]
fn constant_finishes_need_no_uvs_but_varying_maps_require_set_zero() {
    let constant = json!({"version":1,"size":[32,32],"nodes":[],
        "outputs":{"base_color":[0.1,0.2,0.3]}});
    let no_uv = |doc: &mut Value| {
        doc["meshes"][0]["primitives"][0]["attributes"] = json!({"POSITION":0});
    };
    let scene = gltf_scene(&asset(constant, no_uv)).unwrap();
    let part = &scene.instances[0];
    assert!(part.textures.is_none());
    assert!(
        part.material
            .albedo
            .abs_diff_eq(Vec3::new(0.1, 0.2, 0.3), 1e-5)
    );
    assert!(matches!(
        gltf_scene(&asset(graph(), no_uv)),
        Err(ImportError::MissingUv(0))
    ));
}

#[test]
fn selected_and_captured_variants_use_the_same_shader() {
    let bytes = asset(graph(), |doc| {
        doc["materials"].as_array_mut().unwrap().push(json!({}));
        doc["extensionsUsed"] = json!(["KHR_materials_variants"]);
        doc["extensions"] = json!({"KHR_materials_variants":{"variants":[{"name":"UV"}]}});
        let primitive = &mut doc["meshes"][0]["primitives"][0];
        primitive["material"] = json!(1);
        primitive["extensions"] =
            json!({"KHR_materials_variants":{"mappings":[{"material":0,"variants":[0]}]}});
    });
    let options = GltfOptions::default();
    let selected = options.from_slice_variant(&bytes, 0).unwrap();
    let (mut model, variants) = options.from_slice_variants(&bytes).unwrap();
    assert!(model.scene.instances[0].textures.is_none());
    variants[0].apply(&mut model.scene).unwrap();
    let sample = |part: &ironshot::Instance| part.surface(0, Vec3::new(0.5, 0.25, 0.25), Vec3::Z).0;
    assert!(model.scene.instances[0].textures.is_some());
    assert_eq!(
        sample(&selected.scene.instances[0]),
        sample(&model.scene.instances[0])
    );
}

#[test]
fn invalid_graphs_and_combined_texel_limits_fail_before_baking() {
    let bytes = asset(json!(null), |_| {});
    let error = gltf_scene(&bytes).unwrap_err().to_string();
    assert!(
        error.contains("material 0 extras.ironshot_shader"),
        "{error}"
    );
    let mut shader = graph();
    shader["size"] = json!([1024, 1024]);
    let bytes = asset(shader, |doc| {
        doc["materials"] = Value::Array(vec![doc["materials"][0].clone(); 5]);
    });
    let error = gltf_scene(&bytes).unwrap_err().to_string();
    assert!(
        error.contains("material 4 extras.ironshot_shader") && error.contains("texels"),
        "{error}"
    );
}

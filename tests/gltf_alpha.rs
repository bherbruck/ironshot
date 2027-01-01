#![cfg(feature = "import")]

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ironshot::{
    Scene, export,
    glam::{Vec3, Vec4},
    import::{self, ImportError},
    shading::AlphaMode,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn model(material: Value) -> Value {
    let points = [
        [-1f32, -1., 0.],
        [1., -1., 0.],
        [1., 1., 0.],
        [-1., -1., 0.],
        [1., 1., 0.],
        [-1., 1., 0.],
    ];
    let bytes: Vec<u8> = points
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    json!({
        "asset":{"version":"2.0"},
        "buffers":[{"byteLength":bytes.len(),"uri":format!("data:application/octet-stream;base64,{}",STANDARD.encode(bytes))}],
        "bufferViews":[{"buffer":0,"byteLength":72}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":6,"type":"VEC3","min":[-1,-1,0],"max":[1,1,0]}],
        "materials":[material],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
        "nodes":[{"mesh":0},{"mesh":0,"translation":[3,0,0]}],
        "scenes":[{"nodes":[0,1]}]
    })
}

fn colors(doc: &mut Value, kind: &str, ty: u32, data: &[u8]) {
    let uri = format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(data)
    );
    doc["buffers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"byteLength":data.len(),"uri":uri}));
    doc["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(json!({"buffer":1,"byteLength":data.len()}));
    doc["accessors"].as_array_mut().unwrap().push(
        json!({"bufferView":1,"componentType":ty,"count":6,"type":kind,"normalized":ty!=5126}),
    );
    doc["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"] = json!(1);
}

fn load(doc: &Value) -> Result<Scene, ImportError> {
    import::gltf_scene(&serde_json::to_vec(doc).unwrap())
}

#[test]
fn modes_factors_and_cutoffs_survive_standard_glb() {
    let default = load(&model(json!({}))).unwrap().instances[0].material;
    assert_eq!(default.alpha_mode, AlphaMode::Opaque);
    assert_eq!(default.opacity, 1.);
    let mut doc = model(json!({"pbrMetallicRoughness":{"baseColorFactor":[0.4,0.7,1.0,0.36]}}));
    for (mode, cutoff, expected) in [
        ("OPAQUE", None, AlphaMode::Opaque),
        ("MASK", None, AlphaMode::Mask { cutoff: 0.5 }),
        ("MASK", Some(0.), AlphaMode::Mask { cutoff: 0. }),
        ("MASK", Some(0.36), AlphaMode::Mask { cutoff: 0.36 }),
        ("MASK", Some(1.25), AlphaMode::Mask { cutoff: 1.25 }),
        ("BLEND", Some(0.2), AlphaMode::Blend),
    ] {
        let m = &mut doc["materials"][0];
        m["alphaMode"] = json!(mode);
        if let Some(cutoff) = cutoff {
            m["alphaCutoff"] = json!(cutoff);
        }
        let scene = load(&doc).unwrap();
        let material = scene.instances[0].material;
        assert_eq!(material.alpha_mode, expected);
        assert_eq!(material.opacity, 0.36);
        let bytes = export::glb(&scene).unwrap();
        let raw = gltf::Gltf::from_slice(&bytes).unwrap();
        let m = raw.materials().next().unwrap();
        assert_eq!(m.pbr_metallic_roughness().base_color_factor()[3], 0.36);
        assert_eq!(
            m.alpha_cutoff(),
            match expected {
                AlphaMode::Mask { cutoff } => Some(cutoff),
                _ => None,
            }
        );
        assert_eq!(
            import::gltf_scene(&bytes).unwrap().instances[0].material,
            material
        );
    }
}

#[test]
fn material_dedup_keeps_independent_alpha_settings() {
    let mut scene = load(&model(json!({}))).unwrap();
    let base = scene.instances[0].clone();
    scene.instances[1].material.alpha_mode = AlphaMode::Blend;
    for cutoff in [0.4, 0.6] {
        let mut part = base.clone();
        part.material.alpha_mode = AlphaMode::Mask { cutoff };
        scene.push(part);
    }
    let mut part = base;
    part.material.opacity = 0.3;
    part.material.alpha_mode = AlphaMode::Blend;
    scene.push(part);
    let bytes = export::glb(&scene).unwrap();
    assert_eq!(gltf::Gltf::from_slice(&bytes).unwrap().materials().len(), 5);
    let decoded = import::gltf_scene(&bytes).unwrap();
    for (a, b) in scene.instances.iter().zip(&decoded.instances) {
        assert_eq!(a.material, b.material);
    }
}

#[test]
fn invalid_modes_cutoffs_and_factors_are_rejected() {
    for invalid in [
        json!({"alphaMode":"MULTIPLY"}),
        json!({"alphaMode":"MASK","alphaCutoff":-0.1}),
        json!({"alphaMode":"BLEND","pbrMetallicRoughness":{"baseColorFactor":[0,0,0,1.1]}}),
        json!({"pbrMetallicRoughness":{"baseColorFactor":[1,1,1,-0.25]}}),
    ] {
        assert!(load(&model(invalid)).is_err());
    }
}

#[test]
fn constant_normalized_vertex_factors_need_no_extra_texture() {
    let mut doc = model(
        json!({"alphaMode":"BLEND","pbrMetallicRoughness":{"baseColorFactor":[0.5,0.4,1,0.75]}}),
    );
    colors(&mut doc, "VEC4", 5121, &[255, 128, 0, 160].repeat(6));
    let scene = load(&doc).unwrap();
    let part = &scene.instances[0];
    assert!(part.textures.is_none());
    assert!(
        part.material
            .albedo
            .abs_diff_eq(Vec3::new(0.5, 0.4 * 128. / 255., 0.), 1e-6)
    );
    assert!((part.material.opacity - 0.75 * 160. / 255.).abs() < 1e-6);
    assert!(Arc::ptr_eq(&part.mesh, &scene.instances[1].mesh));
}

#[test]
fn varying_vertex_rgb_and_alpha_bake_without_a_source_uv_stream() {
    let mut doc =
        model(json!({"alphaMode":"BLEND","pbrMetallicRoughness":{"baseColorFactor":[1,1,1,0.6]}}));
    let tints = [
        Vec4::X,
        Vec4::Y + Vec4::W,
        Vec4::Z + Vec4::W,
        Vec4::X,
        Vec4::Z + Vec4::W,
        Vec4::X,
    ];
    let bytes = tints
        .into_iter()
        .flat_map(|v| v.to_array())
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    colors(&mut doc, "VEC4", 5126, &bytes);
    let scene = load(&doc).unwrap();
    let part = &scene.instances[0];
    assert!(Arc::ptr_eq(
        part.textures.as_ref().unwrap(),
        scene.instances[1].textures.as_ref().unwrap()
    ));
    let weights = Vec3::new(0.32, 0.25, 0.43);
    let (sample, _) = part.surface(0, weights, Vec3::Z);
    assert!(sample.albedo.abs_diff_eq(weights, 0.006));
    assert!((part.coverage(0, weights) - 0.6 * 0.68).abs() < 0.003);
    let bytes = export::glb(&scene).unwrap();
    let decoded = import::gltf_scene(&bytes).unwrap();
    assert_eq!(decoded.instances[0].surface(0, weights, Vec3::Z).0, sample);
}

#[test]
fn vertex_accessor_types_counts_and_values_are_checked() {
    for (kind, ty, data) in [
        (
            "VEC3",
            5126,
            vec![1.5f32; 18]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        ),
        ("VEC4", 5126, vec![0; 64]),
        ("VEC2", 5121, vec![0; 12]),
        ("VEC4", 5122, vec![0; 48]),
    ] {
        let mut doc = model(json!({}));
        colors(&mut doc, kind, ty, &data);
        assert!(load(&doc).is_err());
    }
    let mut doc = model(json!({}));
    colors(&mut doc, "VEC3", 5121, &[255; 18]);
    doc["accessors"][1]["normalized"] = json!(false);
    assert!(load(&doc).is_err());
}

#[test]
fn flat_face_colors_use_a_texel_each_and_normalized_rgb_defaults_to_full_alpha() {
    let mut doc = model(json!({"alphaMode":"BLEND"}));
    let values = [[65535u16, 0, 0]; 3]
        .into_iter()
        .chain([[0, 0, 65535]; 3])
        .flatten()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    colors(&mut doc, "VEC3", 5123, &values);
    let scene = load(&doc).unwrap();
    let part = &scene.instances[0];
    let texture = &part
        .textures
        .as_ref()
        .unwrap()
        .base_color
        .as_ref()
        .unwrap()
        .texture;
    assert_eq!(texture.rgba().len(), 8);
    for (face, expected) in [Vec3::X, Vec3::Z].into_iter().enumerate() {
        let weights = Vec3::splat(1. / 3.);
        assert_eq!(part.surface(face, weights, Vec3::Z).0.albedo, expected);
        assert_eq!(part.coverage(face, weights), 1.);
    }
}

#[test]
fn cpu_render_from_glb_masks_at_equality_then_blends_in_linear_light() {
    use ironshot::{
        Camera, Frame, Projection, Rasterizer,
        glam::{Mat4, Vec2},
        texture::{Filter, Texture, TextureMap, TextureSet},
    };
    let mut scene = load(&model(json!({}))).unwrap();
    scene.instances.truncate(1);
    scene.lighting.ambient = Vec3::ONE;
    scene.lighting.lights.clear();
    scene.instances[0].material.albedo = Vec3::Z;
    let mut overlay = scene.instances[0].clone();
    overlay.material.alpha_mode = AlphaMode::Blend;
    overlay.material.opacity = 0.25;
    overlay.material.albedo = Vec3::X;
    overlay.transform = Mat4::from_translation(Vec3::Z * 0.4);
    scene.push(overlay);
    let mut cutout = scene.instances[0].clone();
    cutout.mesh = Arc::new(
        (*cutout.mesh)
            .clone()
            .with_uvs(vec![
                Vec2::Y,
                Vec2::ONE,
                Vec2::X,
                Vec2::Y,
                Vec2::X,
                Vec2::ZERO,
            ])
            .unwrap(),
    );
    cutout.transform = Mat4::from_translation(Vec3::Z * 0.2);
    cutout.material.albedo = Vec3::ONE;
    cutout.material.alpha_mode = AlphaMode::Mask { cutoff: 0.5 };
    cutout.material.opacity = 0.5;
    let map = TextureMap {
        filter: Filter::Nearest,
        ..TextureMap::new(Texture::from_rgba8(2, 1, vec![0, 255, 0, 0, 0, 255, 0, 255]).unwrap())
    };
    scene.push(cutout.with_textures(TextureSet {
        base_color: Some(map),
        ..Default::default()
    }));
    let bytes = export::glb_with_cameras(&scene, &[]).unwrap();
    let mut scene = import::gltf_scene(&bytes).unwrap();
    let camera = Camera {
        eye: Vec3::Z * 4.,
        target: Vec3::ZERO,
        up: Vec3::Y,
        projection: Projection::Orthographic { height: 2. },
        ..Default::default()
    };
    let mut frame = Frame::new(32, 32).unwrap();
    frame.enable_linear();
    let mut renderer = Rasterizer::default();
    renderer.render(&scene, &camera, &mut frame);
    let rgb = frame.linear().unwrap();
    let (left, right) = (16 * 32 + 6, 16 * 32 + 26);
    assert!(rgb[left].abs_diff_eq(Vec3::new(0.25, 0., 0.75), 1e-5));
    assert!(rgb[right].abs_diff_eq(Vec3::new(0.25, 0.75, 0.), 1e-5));
    scene.instances[0].visible = false;
    renderer.render_transparent(&scene, &camera, &mut frame);
    assert_eq!(frame.rgba()[4 * left + 3], 64);
    assert_eq!(frame.rgba()[4 * right + 3], 255);
}

fn variants() -> Value {
    let mut doc = model(json!({}));
    doc["extensionsUsed"] = json!(["KHR_materials_variants"]);
    doc["extensionsRequired"] = doc["extensionsUsed"].clone();
    doc["extensions"] =
        json!({"KHR_materials_variants":{"variants":[{"name":"Copper"},{"name":"Film"}]}});
    doc["materials"].as_array_mut().unwrap().extend([
        json!({"pbrMetallicRoughness":{"baseColorFactor":[0.95,0.62,0.54,1]}}),
        json!({"alphaMode":"BLEND","pbrMetallicRoughness":{"baseColorFactor":[0.3,0.6,1,0.35]}}),
    ]);
    let primitives = doc["meshes"][0]["primitives"].as_array_mut().unwrap();
    primitives.push(primitives[0].clone());
    primitives[0]["extensions"] = json!({"KHR_materials_variants":{"mappings":[
        {"material":1,"variants":[0]},{"material":2,"variants":[1]}
    ]}});
    doc
}

#[test]
fn variant_selection_changes_only_mapped_primitives_and_exports_chosen_finish() {
    let bytes = serde_json::to_vec(&variants()).unwrap();
    let options = import::GltfOptions::default();
    let original = options.from_slice(&bytes).unwrap();
    assert_eq!(original.variants, ["Copper", "Film"]);
    let default = original.scene.instances[0].material;
    assert_eq!(default.albedo, Vec3::ONE);
    let copper = options.from_slice_variant(&bytes, 0).unwrap();
    assert_eq!(
        copper.scene.instances[0].material.albedo,
        Vec3::new(0.95, 0.62, 0.54)
    );
    let film = options.from_slice_variant(&bytes, 1).unwrap();
    let selected = film.scene.instances[0].material;
    assert_eq!(selected.alpha_mode, AlphaMode::Blend);
    assert_eq!(selected.opacity, 0.35);
    assert_eq!(film.scene.instances[1].material, default);
    assert_eq!(film.scene.instances[2].material, selected);
    let restored = import::gltf_scene(&export::glb(&film.scene).unwrap()).unwrap();
    assert_eq!(restored.instances[0].material, selected);
    assert_eq!(restored.instances[1].material, default);
    assert!(matches!(
        options.from_slice_variant(&bytes, 2),
        Err(ImportError::Variant {
            requested: 2,
            available: 2
        })
    ));
}

#[test]
fn variants_validate_mappings_before_resource_resolution() {
    for invalid in [
        json!({"material":12,"variants":[1]}),
        json!({"material":2,"variants":[]}),
        json!({"material":2,"variants":[0]}),
        json!({"material":2,"variants":[9]}),
    ] {
        let mut doc = variants();
        doc["meshes"][0]["primitives"][0]["extensions"]["KHR_materials_variants"]["mappings"][1] =
            invalid;
        doc["buffers"][0]["uri"] = json!("untouched.bin");
        let bytes = serde_json::to_vec(&doc).unwrap();
        assert!(
            import::gltf_scene_with_buffers(&bytes, |_, _| panic!("invalid variant reached I/O"))
                .is_err()
        );
    }
}

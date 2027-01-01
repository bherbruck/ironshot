#![cfg(feature = "import")]

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ironshot::{
    Camera, Frame, Lighting, Projection, Rasterizer, Scene, export,
    glam::{Affine2, Vec2, Vec3},
    import::{self, GltfOptions, ImportError},
    texture::{Texture, TextureMap, Wrap},
};
use serde_json::{Value, json};
use std::{io::Cursor, sync::Arc};

const PRIMARY: [[f32; 2]; 4] = [[0., 1.], [1., 1.], [1., 0.], [0., 0.]];
const ROTATED: [[f32; 2]; 4] = [[1., 1.], [1., 0.], [0., 0.], [0., 1.]];
const INDEPENDENT: [[f32; 2]; 4] = [[0., 1.], [1., 1.], [0.9, 0.1], [0.65, 0.8]];

fn image(kind: u8) -> image::RgbaImage {
    image::ImageBuffer::from_fn(16, 16, |x, y| {
        let (x, y) = (x as u8, y as u8);
        image::Rgba(match kind {
            0 => [16 + x * 14, 40 + y * 11, 45 + x * 8, x * 17],
            1 => [8 + y * 3, 22 + 14 * x, 230 - 12 * y, 255],
            _ => [128, 255, 255, 255],
        })
    })
}
fn png(kind: u8) -> Value {
    let mut data = Cursor::new(Vec::new());
    image(kind)
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    json!({"uri":format!("data:image/png;base64,{}",STANDARD.encode(data.into_inner()))})
}
fn model(secondary: [[f32; 2]; 4]) -> Value {
    let mut data = Vec::new();
    let position = [[-1f32, -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]];
    data.extend(position.into_iter().flatten().flat_map(f32::to_le_bytes));
    for uv in [PRIMARY, secondary] {
        data.extend(uv.into_iter().flatten().flat_map(f32::to_le_bytes));
    }
    data.extend([0u16, 1, 2, 0, 2, 3].into_iter().flat_map(u16::to_le_bytes));
    data.extend(
        [[0., 0., 0.4]; 4]
            .into_iter()
            .flatten()
            .flat_map(f32::to_le_bytes),
    );
    data.extend([0., 1., 0., 1.].into_iter().flat_map(f32::to_le_bytes));
    json!({
        "asset":{"version":"2.0"},
        "extensionsUsed":["KHR_texture_transform"],
        "buffers":[{"byteLength":data.len(),"uri":format!("data:application/octet-stream;base64,{}",STANDARD.encode(data))}],
        "bufferViews":[
            {"buffer":0,"byteLength":48},
            {"buffer":0,"byteOffset":48,"byteLength":32},
            {"buffer":0,"byteOffset":80,"byteLength":32},
            {"buffer":0,"byteOffset":112,"byteLength":12},
            {"buffer":0,"byteOffset":124,"byteLength":48},
            {"buffer":0,"byteOffset":172,"byteLength":8},
            {"buffer":0,"byteOffset":180,"byteLength":8}
        ],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[-1,-1,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5126,"count":4,"type":"VEC2"},
            {"bufferView":2,"componentType":5126,"count":4,"type":"VEC2"},
            {"bufferView":3,"componentType":5123,"count":6,"type":"SCALAR"},
            {"bufferView":4,"componentType":5126,"count":4,"type":"VEC3","min":[0,0,0.4],"max":[0,0,0.4]},
            {"bufferView":5,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[1]},
            {"bufferView":6,"componentType":5126,"count":2,"type":"SCALAR"}
        ],
        "samplers":[{"wrapS":33648,"wrapT":33071}],
        "textures":[{"source":0,"sampler":0},{"source":1,"sampler":0},{"source":2,"sampler":0}],
        "images":[png(0),png(1),png(2)],
        "materials":[{
            "pbrMetallicRoughness":{"metallicFactor":0,"baseColorTexture":{"index":0}},
            "emissiveTexture":{"index":1,"extensions":{"KHR_texture_transform":{"texCoord":1,"scale":[1.5,1],"offset":[0.25,0]}}},
            "emissiveFactor":[1,1,1],
            "normalTexture":{"index":2}
        }],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1,"TEXCOORD_1":2},"indices":3,"material":0}]}],
        "nodes":[{"mesh":0},{"mesh":0,"translation":[4,0,0]}],
        "scenes":[{"nodes":[0,1]}]
    })
}
fn load(doc: &Value) -> Result<Scene, ImportError> {
    import::gltf_scene(&serde_json::to_vec(doc).unwrap())
}

#[test]
fn a_single_alternate_set_requires_no_rebake() {
    let mut doc = model(INDEPENDENT);
    doc["materials"][0]["normalTexture"]["texCoord"] = json!(1);
    doc["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["texCoord"] = json!(1);
    let scene = load(&doc).unwrap();
    let part = &scene.instances[0];
    assert_eq!(part.mesh.uvs().unwrap(), INDEPENDENT.map(Vec2::from_array));
    assert_eq!(
        part.textures
            .as_ref()
            .unwrap()
            .emission
            .as_ref()
            .unwrap()
            .texture
            .width(),
        16
    );
}

#[test]
fn aligned_sets_compose_the_authored_transform_and_share_texels() {
    let scene = load(&model(ROTATED)).unwrap();
    let part = &scene.instances[0];
    assert_eq!(part.mesh.positions().len(), 4);
    assert!(Arc::ptr_eq(&part.mesh, &scene.instances[1].mesh));
    let map = part.textures.as_ref().unwrap().emission.as_ref().unwrap();
    assert_eq!(map.texture.rgba(), image(1).as_raw());
    for (uv, [x, y]) in PRIMARY.into_iter().zip(ROTATED) {
        assert!(
            map.transform
                .transform_point2(Vec2::from_array(uv))
                .abs_diff_eq(Vec2::new(1.5 * x + 0.25, y), 1e-6)
        );
    }
    export::glb(&scene).unwrap();
}

#[test]
fn missing_or_malformed_secondary_channels_are_errors() {
    let mut doc = model(INDEPENDENT);
    doc["accessors"][2]["count"] = json!(3);
    assert!(load(&doc).is_err());
    doc["materials"][0]["emissiveTexture"]["extensions"]["KHR_texture_transform"]["texCoord"] =
        json!(7);
    assert!(matches!(load(&doc), Err(ImportError::MissingUv(7))));
}

fn draw(scene: &mut Scene) -> Frame {
    scene.lighting = Lighting {
        ambient: Vec3::splat(0.75),
        lights: vec![],
        ..Default::default()
    };
    let camera = Camera {
        eye: Vec3::Z * 2.,
        target: Vec3::ZERO,
        up: Vec3::Y,
        projection: Projection::Orthographic { height: 2. },
        ..Default::default()
    };
    let mut frame = Frame::new(256, 256).unwrap();
    frame.enable_linear();
    Rasterizer::default().render(scene, &camera, &mut frame);
    frame
}

#[test]
fn independent_islands_render_both_maps_and_preserve_normal_basis() {
    let mut scene = load(&model(INDEPENDENT)).unwrap();
    let frame = draw(&mut scene);
    let part = &scene.instances[0];
    assert_eq!(part.mesh.positions().len(), 6);
    assert!(Arc::ptr_eq(&part.mesh, &scene.instances[1].mesh));
    assert!(Arc::ptr_eq(
        part.textures.as_ref().unwrap(),
        scene.instances[1].textures.as_ref().unwrap()
    ));
    let maps = part.textures.as_ref().unwrap();
    let alpha = maps.base_color.as_ref().unwrap().texture.rgba();
    assert!(
        alpha
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] > 0 && p[3] < 255)
    );
    let original = |kind| TextureMap {
        wrap_u: Wrap::Mirror,
        wrap_v: Wrap::Clamp,
        ..TextureMap::new(Texture::from_rgba8(16, 16, image(kind).into_raw()).unwrap())
    };
    let base = original(0);
    let mut glow = original(1);
    glow.transform =
        Affine2::from_scale_angle_translation(Vec2::new(1.5, 1.), 0., Vec2::new(0.25, 0.));
    let corners = INDEPENDENT.map(Vec2::from_array);
    for (x, y) in [(31, 50), (199, 213), (122, 127), (187, 81), (53, 230)] {
        let u = (x as f32 + 0.5) / 256.;
        let v = (y as f32 + 0.5) / 256.;
        let h = 1. - v;
        let (face, uvw, ids) = if h <= u {
            (0, Vec3::new(1. - u, u - h, h), [0, 1, 2])
        } else {
            (1, Vec3::new(1. - h, u, h - u), [0, 2, 3])
        };
        let [a, b, c] = ids.map(|i| corners[i]);
        let secondary = uvw.x * a + uvw.y * b + uvw.z * c;
        let expected = 0.75 * base.sample_color(Vec2::new(u, v)) + glow.sample_color(secondary);
        let actual = frame.linear().unwrap()[y * 256 + x];
        assert!(
            actual.abs_diff_eq(expected, 0.013),
            "({x},{y}): {actual} vs {expected}"
        );
        let (_, normal) = part.surface(face, uvw, Vec3::Z);
        assert!(normal.y < -0.68 && normal.x.abs() < 0.01);
    }
    let mut restored = import::gltf_scene(&export::glb(&scene).unwrap()).unwrap();
    assert_eq!(draw(&mut restored).rgba(), frame.rgba());
}

#[test]
fn independent_data_maps_are_baked_in_linear_space() {
    let mut doc = model(INDEPENDENT);
    doc["extensionsUsed"] = json!(["KHR_texture_transform", "KHR_materials_transmission"]);
    let material = &mut doc["materials"][0];
    material["pbrMetallicRoughness"]["metallicFactor"] = json!(0.75);
    material["pbrMetallicRoughness"]["metallicRoughnessTexture"] = json!({"index":0,"texCoord":1});
    material["extensions"] = json!({"KHR_materials_transmission":{
        "transmissionFactor":0.8,"transmissionTexture":{"index":0,"texCoord":1}
    }});
    let scene = load(&doc).unwrap();
    let (material, _) = scene.instances[0].surface(1, Vec3::new(0.2, 0.5, 0.3), Vec3::Z);
    let [a, _, b, c] = INDEPENDENT.map(Vec2::from_array);
    let uv = a * 0.2 + b * 0.5 + c * 0.3;
    let data =
        TextureMap::new(Texture::from_rgba8(16, 16, image(0).into_raw()).unwrap()).sample_data(uv);
    assert!((material.metallic - 0.75 * data.z).abs() < 0.003);
    assert!((material.roughness - data.y).abs() < 0.003);
    assert!((material.transmission - 0.8 * data.x).abs() < 0.003);
}

#[test]
fn morph_seek_uses_original_indices_then_reapplies_face_layout() {
    let mut doc = model(INDEPENDENT);
    doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":4}]);
    doc["animations"] = json!([{"channels":[{"sampler":0,"target":{"node":0,"path":"weights"}}],"samplers":[{"input":5,"output":6}]}]);
    let (mut scene, clip) = import::gltf_animated(&serde_json::to_vec(&doc).unwrap(), 0).unwrap();
    let initial = draw(&mut scene);
    clip.try_pose(&mut scene, 1.).unwrap();
    let part = &scene.instances[0];
    assert_eq!(part.mesh.positions().len(), 6);
    assert!(
        part.mesh
            .positions()
            .iter()
            .all(|p| (p.z - 0.4).abs() < 1e-6)
    );
    assert_eq!(draw(&mut scene).rgba(), initial.rgba());
    clip.try_pose(&mut scene, 0.).unwrap();
    assert_eq!(draw(&mut scene).rgba(), initial.rgba());
}

#[test]
fn transformed_cutout_alpha_survives_independent_uvs_and_glb() {
    let mut doc = model(INDEPENDENT);
    let material = &mut doc["materials"][0];
    material["alphaMode"] = json!("MASK");
    material["alphaCutoff"] = json!(0.36);
    let pbr = &mut material["pbrMetallicRoughness"];
    pbr["baseColorFactor"] = json!([1., 1., 1., 0.72]);
    pbr["baseColorTexture"]["extensions"] =
        json!({"KHR_texture_transform":{"scale":[-1,1],"offset":[1,0]}});
    let scene = load(&doc).unwrap();
    let bytes = export::glb(&scene).unwrap();
    let restored = import::gltf_scene(&bytes).unwrap();
    for asset in [&scene, &restored] {
        let part = &asset.instances[0];
        assert_eq!(part.mesh.positions().len(), 6);
        assert_eq!(part.coverage(0, Vec3::new(0.8, 0.1, 0.1)), 1.);
        assert_eq!(part.coverage(0, Vec3::new(0.1, 0.8, 0.1)), 0.);
    }
}

#[test]
fn vertex_tint_and_base_alpha_multiply_before_atlas_quantization() {
    let mut doc = model(INDEPENDENT);
    let material = &mut doc["materials"][0];
    material["alphaMode"] = json!("BLEND");
    material["pbrMetallicRoughness"]["baseColorFactor"] = json!([1., 1., 1., 0.7]);
    add_vertex_colors(&mut doc);
    let scene = load(&doc).unwrap();
    let restored = import::gltf_scene(&export::glb(&scene).unwrap()).unwrap();
    let map = TextureMap::new(Texture::from_rgba8(16, 16, image(0).into_raw()).unwrap());
    let weights = Vec3::new(0.37, 0.20, 0.43);
    let uv = Vec2::new(1. - weights.x, 1. - weights.z);
    let expected = map.sample_color(uv) * weights;
    let coverage = 0.7 * map.sample_alpha(uv) * (weights.x + weights.y * 128. / 255.);
    for part in [&scene.instances[0], &restored.instances[0]] {
        assert!(
            part.surface(0, weights, Vec3::Z)
                .0
                .albedo
                .abs_diff_eq(expected, 0.006)
        );
        assert!((part.coverage(0, weights) - coverage).abs() < 0.003);
    }
}

fn add_vertex_colors(doc: &mut Value) {
    let colors = [
        [255, 0, 0, 255],
        [0, 255, 0, 128],
        [0, 0, 255, 0],
        [255, 255, 255, 255],
    ];
    let uri = format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(colors.as_flattened())
    );
    doc["buffers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"byteLength":16,"uri":uri}));
    doc["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(json!({"buffer":1,"byteLength":16}));
    doc["accessors"].as_array_mut().unwrap().push(
        json!({"bufferView":7,"componentType":5121,"count":4,"type":"VEC4","normalized":true}),
    );
    doc["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"] = json!(7);
}

fn alternate_finish() -> Value {
    let mut doc = model(INDEPENDENT);
    doc["extensionsUsed"]
        .as_array_mut()
        .unwrap()
        .push(json!("KHR_materials_variants"));
    doc["extensions"] = json!({"KHR_materials_variants":{"variants":[{"name":"Twill"}]}});
    doc["meshes"][0]["primitives"][0]["extensions"] =
        json!({"KHR_materials_variants":{"mappings":[{"material":1,"variants":[0]}]}});
    let mut alternate = doc["materials"][0].clone();
    alternate["pbrMetallicRoughness"]["baseColorTexture"]["index"] = json!(1);
    doc["materials"].as_array_mut().unwrap().push(alternate);
    doc
}

#[test]
fn material_variants_keep_distinct_bakes_on_a_common_atlas() {
    let bytes = serde_json::to_vec(&alternate_finish()).unwrap();
    let options = import::GltfOptions::default();
    let (model, finishes) = options.from_slice_variants(&bytes).unwrap();
    let copy = export::glb_with_variants(&model.scene, None, &finishes).unwrap();
    // The two base maps differ. The emission and normal maps are shared.
    assert_eq!(gltf::Gltf::from_slice(&copy).unwrap().images().len(), 4);
    let original = options.from_slice_variant(&bytes, 0).unwrap();
    let restored = options.from_slice_variant(&copy, 0).unwrap();
    let pixels = |scene: &Scene| {
        scene.instances[0]
            .textures
            .as_ref()
            .unwrap()
            .base_color
            .as_ref()
            .unwrap()
            .texture
            .rgba()
            .to_vec()
    };
    assert_ne!(pixels(&model.scene), pixels(&original.scene));
    assert_eq!(pixels(&original.scene), pixels(&restored.scene));
    assert_eq!(
        original.scene.instances[0].mesh.uvs(),
        restored.scene.instances[0].mesh.uvs()
    );
}

#[test]
fn independent_variant_uvs_preserve_sampling_and_rigid_animation() {
    let mut doc = alternate_finish();
    doc["materials"][1] = json!({
        "pbrMetallicRoughness":{"baseColorTexture":{"index":1,"texCoord":1}}
    });
    let bytes = serde_json::to_vec(&doc).unwrap();
    let options = import::GltfOptions::default();
    assert!(options.from_slice(&bytes).is_ok());
    let alternate = options.from_slice_variant(&bytes, 0).unwrap();
    assert_eq!(
        alternate.scene.instances[0].mesh.uvs().unwrap(),
        INDEPENDENT.map(Vec2::from_array)
    );
    let (mut model, finishes) = options.from_slice_variants(&bytes).unwrap();
    assert_eq!(model.scene.instances[0].mesh.positions().len(), 6);
    let mut clip = export::TransformClip::new(&model.scene, 1).unwrap();
    model.scene.instances[0].transform = ironshot::glam::Mat4::from_translation(Vec3::Z);
    clip.push(&model.scene).unwrap();
    let copy = clip.glb_with_variants(&finishes).unwrap();
    let animated = GltfOptions {
        scene: None,
        clip: Some(0),
    };
    let mut restored = animated.from_slice_variant(&copy, 0).unwrap();
    let mut default = animated.from_slice(&copy).unwrap();
    let original = options.from_slice(&bytes).unwrap();
    for time in [1., 0.25, 0.] {
        restored.try_pose(time).unwrap();
        default.try_pose(time).unwrap();
        assert!((restored.scene.instances[0].transform.w_axis.z - time).abs() < 1e-6);
        assert_eq!(
            default.scene.instances[0].transform,
            restored.scene.instances[0].transform
        );
        compare_samples(&original.scene, &default.scene, 0.006);
        compare_samples(&alternate.scene, &restored.scene, 0.006);
    }
}

fn compare_samples(reference: &Scene, actual: &Scene, tolerance: f32) {
    for face in [0, 1] {
        for weights in [
            Vec3::new(0.31, 0.24, 0.45),
            Vec3::new(0.18, 0.71, 0.11),
            Vec3::new(0.54, 0.16, 0.30),
        ] {
            let a = &reference.instances[0];
            let b = &actual.instances[0];
            let (expected, normal) = a.surface(face, weights, Vec3::Z);
            let (found, other) = b.surface(face, weights, Vec3::Z);
            assert!(
                normal.abs_diff_eq(other, tolerance),
                "normal {normal:?} vs {other:?}"
            );
            assert!(
                expected.albedo.abs_diff_eq(found.albedo, tolerance),
                "base color {:?} vs {:?}",
                expected.albedo,
                found.albedo
            );
            assert!(
                expected.emission.abs_diff_eq(found.emission, tolerance),
                "emission {:?} vs {:?}",
                expected.emission,
                found.emission
            );
            assert!((a.coverage(face, weights) - b.coverage(face, weights)).abs() < tolerance);
        }
    }
}

#[test]
fn a_changed_primary_channel_can_fold_into_the_variant_transform_without_baking() {
    let mut doc = alternate_finish();
    let coord_data = model(ROTATED);
    doc["buffers"] = coord_data["buffers"].clone();
    doc["materials"][0] = json!({"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}});
    doc["materials"][1] = json!({"alphaMode":"BLEND","pbrMetallicRoughness":{"baseColorTexture":{
        "index":0,"texCoord":0,"extensions":{"KHR_texture_transform":{
            "texCoord":1,"scale":[-0.6,0.85],"rotation":0.34,"offset":[0.75,0.23]
        }}
    }}});
    let options = GltfOptions::default();
    let bytes = serde_json::to_vec(&doc).unwrap();
    let (model, finishes) = options.from_slice_variants(&bytes).unwrap();
    let copy = export::glb_with_variants(&model.scene, None, &finishes).unwrap();
    let glb = gltf::Gltf::from_slice(&copy).unwrap();
    assert_eq!(glb.images().len(), 1);
    assert!(glb.extensions_used().any(|e| e == "KHR_texture_transform"));
    let original = options.from_slice_variant(&bytes, 0).unwrap();
    let restored = options.from_slice_variant(&copy, 0).unwrap();
    assert_eq!(
        restored.scene.instances[0].mesh.uvs().unwrap(),
        PRIMARY.map(Vec2::from_array)
    );
    compare_samples(&original.scene, &restored.scene, 1e-5);
}

#[test]
fn independent_normal_map_frames_keep_rotation_and_handedness() {
    let mut doc = alternate_finish();
    doc["materials"][0] = json!({"normalTexture":{"index":2}});
    doc["materials"][1] =
        json!({"normalTexture":{"index":2,"extensions":{"KHR_texture_transform":{"texCoord":1}}}});
    let mirrored = [[1., 1.], [0., 1.], [0., 0.], [1., 0.]];
    for uvs in [ROTATED, mirrored, INDEPENDENT] {
        doc["buffers"] = model(uvs)["buffers"].clone();
        let options = GltfOptions::default();
        let bytes = serde_json::to_vec(&doc).unwrap();
        let (model, finishes) = options.from_slice_variants(&bytes).unwrap();
        let copy = export::glb_with_variants(&model.scene, None, &finishes).unwrap();
        let default = options.from_slice(&bytes).unwrap();
        let original = options.from_slice_variant(&bytes, 0).unwrap();
        let restored = options.from_slice_variant(&copy, 0).unwrap();
        compare_samples(&default.scene, &model.scene, 1e-5);
        compare_samples(&original.scene, &restored.scene, 0.007);
    }
}

#[test]
fn alternate_footprint_drives_a_single_layout_across_morph_seeks_and_vertex_colors() {
    let mut doc = alternate_finish();
    doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":4}]);
    doc["animations"] = json!([{"channels":[{"sampler":0,"target":{"node":0,"path":"weights"}}],"samplers":[{"input":5,"output":6}]}]);
    doc["materials"][0] = json!({"alphaMode":"BLEND"});
    doc["materials"][1] = json!({"alphaMode":"BLEND","pbrMetallicRoughness":{"baseColorTexture":{
        "index":0,"extensions":{"KHR_texture_transform":{"texCoord":1,"scale":[3,2],"rotation":0.16,"offset":[0.21,0.12]}}
    }}});
    add_vertex_colors(&mut doc);
    let options = GltfOptions {
        scene: None,
        clip: Some(0),
    };
    let bytes = serde_json::to_vec(&doc).unwrap();
    let (mut model, finishes) = options.from_slice_variants(&bytes).unwrap();
    let mut applied = model.clone();
    finishes[0].apply(&mut applied.scene).unwrap();
    let separate = options.from_slice_variant(&bytes, 0).unwrap();
    let plain = options.from_slice(&bytes).unwrap();
    let uvs = applied.scene.instances[0].mesh.uvs().unwrap().to_vec();
    for time in [0.5, 1., 0.] {
        model.try_pose(time).unwrap();
        applied.try_pose(time).unwrap();
        let part = &applied.scene.instances[0];
        assert_eq!(part.mesh.uvs().unwrap(), uvs);
        assert!(
            part.mesh
                .positions()
                .iter()
                .all(|p| (p.z - 0.4 * time).abs() < 1e-6)
        );
        compare_samples(&plain.scene, &model.scene, 0.01);
        compare_samples(&separate.scene, &applied.scene, 1e-6);
    }
}

#[test]
fn unselected_bad_uvs_are_lazy_but_collecting_all_checks_every_used_channel() {
    let mut doc = alternate_finish();
    doc["materials"][1]["normalTexture"]["texCoord"] = json!(7);
    let options = GltfOptions::default();
    let bytes = serde_json::to_vec(&doc).unwrap();
    assert!(options.from_slice(&bytes).is_ok());
    assert!(matches!(
        options.from_slice_variants(&bytes),
        Err(ImportError::MissingUv(7))
    ));
}

#[test]
fn alternate_material_without_a_default_map_can_supply_the_only_uv_stream() {
    let mut doc = alternate_finish();
    // No material on the default primitive. A nonzero set is the only
    // texture input in the configured finishes.
    doc["meshes"][0]["primitives"][0]
        .as_object_mut()
        .unwrap()
        .remove("material");
    doc["materials"][1] = json!({"pbrMetallicRoughness":{"baseColorTexture":{
        "index":0,"extensions":{"KHR_texture_transform":{"texCoord":1}}
    }}});
    let options = GltfOptions::default();
    let bytes = serde_json::to_vec(&doc).unwrap();
    let (model, finishes) = options.from_slice_variants(&bytes).unwrap();
    let part = &model.scene.instances[0];
    assert!(part.textures.is_none());
    assert_eq!(part.mesh.uvs().unwrap(), INDEPENDENT.map(Vec2::from_array));
    let copy = export::glb_with_variants(&model.scene, None, &finishes).unwrap();
    let untouched = options.from_slice(&copy).unwrap();
    assert!(untouched.scene.instances[0].textures.is_none());
    let selected = options.from_slice_variant(&copy, 0).unwrap();
    compare_samples(
        &options.from_slice_variant(&bytes, 0).unwrap().scene,
        &selected.scene,
        1e-6,
    );
}

#[test]
fn transformed_independent_prints_render_after_collecting_applying_and_reexporting() {
    let mut doc = alternate_finish();
    doc["materials"][0] =
        json!({"pbrMetallicRoughness":{"metallicFactor":0,"baseColorTexture":{"index":0}}});
    doc["materials"][1] = json!({"pbrMetallicRoughness":{"metallicFactor":0,"baseColorTexture":{
        "index":0,"extensions":{"KHR_texture_transform":{"texCoord":1,"scale":[-0.65,0.8],"offset":[0.68,0.12]}}
    }}});
    let options = GltfOptions::default();
    let bytes = serde_json::to_vec(&doc).unwrap();
    let (model, finishes) = options.from_slice_variants(&bytes).unwrap();
    let copy = export::glb_with_variants(&model.scene, None, &finishes).unwrap();
    let mut applied = model.scene.clone();
    finishes[0].apply(&mut applied).unwrap();
    assert!(Arc::ptr_eq(
        &applied.instances[0].mesh,
        &model.scene.instances[0].mesh
    ));
    let mut single = options.from_slice_variant(&bytes, 0).unwrap();
    let mut exported = options.from_slice_variant(&copy, 0).unwrap();
    let expected = draw(&mut single.scene);
    let actual = draw(&mut exported.scene);
    assert_eq!(actual.rgba(), draw(&mut applied).rgba());
    let max_error = expected
        .linear()
        .unwrap()
        .iter()
        .zip(actual.linear().unwrap())
        .map(|(a, b)| (*a - *b).abs().max_element())
        .fold(0., f32::max);
    assert!(max_error < 0.015, "largest linear RGB error {max_error}");
    let mut default = options.from_slice(&copy).unwrap();
    assert_ne!(draw(&mut default.scene).rgba(), actual.rgba());
    compare_samples(&load(&doc).unwrap(), &default.scene, 0.007);
}

fn thickness_model(uv: [[f32; 2]; 4]) -> Value {
    let mut doc = model(uv);
    doc["extensionsUsed"] = json!([
        "KHR_texture_transform",
        "KHR_materials_volume",
        "KHR_materials_transmission"
    ]);
    doc["extensionsRequired"] = doc["extensionsUsed"].clone();
    doc["materials"][0] = json!({
        "pbrMetallicRoughness":{"metallicFactor":0.},
        "extensions":{
            "KHR_materials_transmission":{
                "transmissionFactor":0.8,
                "transmissionTexture":{"index":0,"texCoord":0}
            },
            "KHR_materials_volume":{
                "thicknessFactor":3.5,"attenuationDistance":2.,"attenuationColor":[0.25,0.5,1.0],
                "thicknessTexture":{"index":0,"texCoord":0,"extensions":{
                    "KHR_texture_transform":{"texCoord":1,"scale":[0.8,0.7],"offset":[0.1,0.2]}
                }}
            }
        }
    });
    doc
}

#[test]
fn volume_uses_green_from_its_own_uv_channel_for_both_affine_and_atlas_paths() {
    let texture = TextureMap::new(Texture::from_rgba8(16, 16, image(0).into_raw()).unwrap());
    for (uv, vertices, tol) in [(ROTATED, 4, 1e-5), (INDEPENDENT, 6, 0.004)] {
        let scene = load(&thickness_model(uv)).unwrap();
        let copy = export::glb(&scene).unwrap();
        let restored = import::gltf_scene(&copy).unwrap();
        for asset in [&scene, &restored] {
            let part = &asset.instances[0];
            assert_eq!(part.mesh.positions().len(), vertices);
            assert!(Arc::ptr_eq(
                part.textures.as_ref().unwrap(),
                asset.instances[1].textures.as_ref().unwrap()
            ));
            let maps = part.textures.as_ref().unwrap();
            assert_eq!(maps.thickness_factor(), Some(3.5));
            if vertices == 4 {
                assert_eq!(
                    maps.thickness_texture().unwrap().texture.rgba(),
                    image(0).as_raw()
                );
            } else {
                assert_eq!(
                    maps.thickness_texture().unwrap().transform,
                    Affine2::IDENTITY
                );
            }
            let weights = Vec3::new(0.28, 0.49, 0.23);
            for (face, ids) in [(0, [0, 1, 2]), (1, [0, 2, 3])] {
                let sample = |stream: [[f32; 2]; 4]| {
                    let [a, b, c] = ids.map(|i| Vec2::from_array(stream[i]));
                    a * weights.x + b * weights.y + c * weights.z
                };
                let red = texture.sample_data(sample(PRIMARY)).x;
                let green = texture
                    .sample_data(sample(uv) * Vec2::new(0.8, 0.7) + Vec2::new(0.1, 0.2))
                    .y;
                let expected = Vec3::new(0.25, 0.5, 1.).map(|v| v.powf(green));
                let material = part.surface(face, weights, Vec3::Z).0;
                assert!((material.transmission - 0.8 * red).abs() < tol);
                assert!(material.transmittance(2.).abs_diff_eq(expected, tol));
            }
        }
    }
}

#[test]
fn a_variant_can_add_volume_to_a_different_uv_layout_and_reuse_an_atlas() {
    let mut doc = alternate_finish();
    doc["extensionsUsed"].as_array_mut().unwrap().extend([
        json!("KHR_materials_volume"),
        json!("KHR_materials_transmission"),
    ]);
    let mut volume = thickness_model(INDEPENDENT)["materials"][0].clone();
    volume["extensions"]["KHR_materials_transmission"]
        .as_object_mut()
        .unwrap()
        .remove("transmissionTexture");
    doc["materials"][1] = volume;
    let bytes = serde_json::to_vec(&doc).unwrap();
    let options = GltfOptions::default();
    let selected = options.from_slice_variant(&bytes, 0).unwrap();
    let (model, variants) = options.from_slice_variants(&bytes).unwrap();
    let copy = export::glb_with_variants(&model.scene, None, &variants).unwrap();
    let restored = options.from_slice_variant(&copy, 0).unwrap();
    let default = options.from_slice(&copy).unwrap();
    assert!(
        default.scene.instances[0]
            .textures
            .as_ref()
            .unwrap()
            .thickness_texture()
            .is_none()
    );
    let maps = restored.scene.instances[0].textures.as_ref().unwrap();
    assert!(maps.transmission_texture().is_none());
    assert!(maps.thickness_texture().is_some());
    for face in 0..2 {
        let rgb = |scene: &Scene| {
            scene.instances[0]
                .surface(face, Vec3::splat(1. / 3.), Vec3::Z)
                .0
                .transmittance(1.7)
        };
        assert!(rgb(&restored.scene).abs_diff_eq(rgb(&selected.scene), 0.003));
    }
}

#[test]
fn iridescence_follows_uv_override_and_rebakes_alongside_volume_masks() {
    let texture = TextureMap::new(Texture::from_rgba8(16, 16, image(0).into_raw()).unwrap());
    for (uv, vertices, tolerance) in [(ROTATED, 4, 1e-5), (INDEPENDENT, 6, 0.004)] {
        let mut doc = thickness_model(uv);
        doc["extensionsUsed"]
            .as_array_mut()
            .unwrap()
            .push(json!("KHR_materials_iridescence"));
        doc["extensionsRequired"] = doc["extensionsUsed"].clone();
        doc["materials"][0]["extensions"]["KHR_materials_iridescence"] = json!({
            "iridescenceFactor":0.7, "iridescenceIor":1.8,
            "iridescenceThicknessMinimum":600., "iridescenceThicknessMaximum":200.,
            "iridescenceTexture":{"index":0,"texCoord":1,"extensions":{
                "KHR_texture_transform":{"texCoord":0,"scale":[0.5,0.5],"offset":[0.05,0.15]}
            }},
            "iridescenceThicknessTexture":{"index":0,"texCoord":1}
        });
        let scene = load(&doc).unwrap();
        let copy = export::glb(&scene).unwrap();
        let restored = import::gltf_scene(&copy).unwrap();
        for asset in [&scene, &restored] {
            let part = &asset.instances[0];
            assert_eq!(part.mesh.positions().len(), vertices);
            let maps = part.textures.as_ref().unwrap();
            assert!(maps.thickness_texture().is_some());
            assert!(maps.transmission_texture().is_some());
            assert!(maps.iridescence_texture().is_some());
            assert!(maps.iridescence_thickness_texture().is_some());
            for (face, ids) in [(0, [0, 1, 2]), (1, [0, 2, 3])] {
                let sample = |stream: [[f32; 2]; 4]| {
                    let [a, b, c] = ids.map(|i| Vec2::from_array(stream[i]));
                    (a + b + c) / 3.
                };
                let red = texture
                    .sample_data(sample(PRIMARY) * 0.5 + Vec2::new(0.05, 0.15))
                    .x;
                let green = texture.sample_data(sample(uv)).y;
                let film = part
                    .surface(face, Vec3::splat(1. / 3.), Vec3::Z)
                    .0
                    .iridescence
                    .unwrap();
                assert!((film.factor - 0.7 * red).abs() < tolerance);
                assert!((film.maximum_nm - (600. - 400. * green)).abs() < tolerance * 400.);
            }
        }
        doc["materials"][0]["extensions"]["KHR_materials_iridescence"]["iridescenceThicknessTexture"]
            ["texCoord"] = json!(2);
        assert!(matches!(load(&doc), Err(ImportError::MissingUv(2))));
    }
}

#[test]
fn film_only_sampler_avoids_spurious_glb_transmission() {
    let mut doc = model(ROTATED);
    doc["extensionsUsed"] = json!(["KHR_materials_iridescence"]);
    doc["materials"][0] = json!({"extensions":{"KHR_materials_iridescence":{
        "iridescenceFactor":1., "iridescenceTexture":{"index":0}
    }}});
    let scene = load(&doc).unwrap();
    let copy = export::glb(&scene).unwrap();
    let gltf = gltf::Gltf::from_slice(&copy).unwrap();
    assert_eq!(gltf.images().len(), 1);
    let material = gltf.materials().next().unwrap();
    assert!(material.transmission().is_none() && material.volume().is_none());
    let asset = import::gltf_scene(&copy).unwrap();
    let part = &asset.instances[0];
    let maps = part.textures.as_ref().unwrap();
    assert!(maps.transmission_texture().is_none());
    assert!(maps.iridescence_texture().is_some());
    assert!(maps.iridescence_thickness_texture().is_none());
    let film = part
        .surface(0, Vec3::splat(1. / 3.), Vec3::Z)
        .0
        .iridescence
        .unwrap();
    assert_eq!(film.maximum_nm, 400.);
    assert!(film.factor > 0. && film.factor < 1.);
}

#[test]
fn cryptomatte_keeps_distinct_film_samplers_and_factors_apart() {
    use ironshot::{shading::Iridescence, texture::TextureSet, trace::passes::MaterialIds};

    let mut doc = model(ROTATED);
    doc["materials"][0] = json!({"pbrMetallicRoughness":{"metallicFactor":1.}});
    let mut scene = load(&doc).unwrap();
    let film = Iridescence {
        factor: 1.,
        ..Default::default()
    };
    let red = TextureMap::new(Texture::from_rgba8(16, 16, image(0).into_raw()).unwrap());
    let mut shifted = red.clone();
    shifted.transform = Affine2::from_translation(Vec2::splat(0.25));
    for part in &mut scene.instances {
        part.material.iridescence = Some(film);
        part.textures = Some(
            TextureSet::default()
                .with_iridescence_textures(Some(red.clone()), None)
                .into(),
        );
    }
    let [a, b] = [scene.instances[0].id, scene.instances[1].id];
    let ids = MaterialIds::from_scene(&scene);
    assert_eq!(ids.get(a), ids.get(b));
    scene.instances[1]
        .material
        .iridescence
        .as_mut()
        .unwrap()
        .factor = 0.5;
    let ids = MaterialIds::from_scene(&scene);
    assert_ne!(ids.get(a), ids.get(b));
    scene.instances[1].material.iridescence = Some(film);
    let maps = TextureSet::default().with_iridescence_textures(Some(shifted), None);
    scene.instances[1].textures = Some(maps.clone().into());
    let ids = MaterialIds::from_scene(&scene);
    assert_ne!(ids.get(a), ids.get(b));
    assert!(maps.with_iridescence_textures(None, None).is_empty());
}

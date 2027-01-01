#![cfg(feature = "import")]

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ironshot::{
    Camera, Frame, Lighting, Projection, Rasterizer, Scene, export,
    glam::{Affine2, Vec2, Vec3},
    import::{self, ImportError},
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
fn independent_variant_uvs_still_work_when_selected_individually() {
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
    assert!(options.from_slice_variants(&bytes).is_err());
}

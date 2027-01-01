use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use glam::Vec3;
use std::sync::Arc;

#[test]
fn binary_stl_solid_header_is_unambiguous() {
    let mut bytes = [0_u8; 134];
    bytes[..5].copy_from_slice(b"solid");
    bytes[80] = 1;
    bytes[108..112].copy_from_slice(&1f32.to_le_bytes());
    bytes[124..128].copy_from_slice(&1f32.to_le_bytes());
    let mesh = stl(&bytes).unwrap();
    assert_eq!(mesh.positions(), &[Vec3::ZERO, Vec3::X, Vec3::Y]);
    assert!(stl(&bytes[..133]).is_err());
}

#[test]
fn ascii_stl_rejects_unfinished_facet() {
    let data = "solid part\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid part";
    let mesh = stl(data.as_bytes()).unwrap();
    assert_eq!(mesh.indices(), &[[0, 1, 2]]);
    assert!(mesh.normals().is_none());
    assert!(stl(data.replace("endloop", "").as_bytes()).is_err());
}

#[test]
fn obj_relative_indices_per_corner_normals_and_quad() {
    let data =
        "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 1 1\nvn 1 0 0\nf -4/1/1 -3 -2/1 -1//1 # quad";
    let mesh = obj(data).unwrap();
    assert_eq!(mesh.indices(), &[[0, 1, 2], [0, 2, 3]]);
    assert_eq!(
        mesh.normals().unwrap(),
        &[Vec3::X, Vec3::Z, Vec3::Z, Vec3::X]
    );
    assert!(matches!(
        obj(&data.replace("-3", "-5")),
        Err(ImportError::Obj(7))
    ));
}

const JSON: &str = r#"{
    "asset":{"version":"2.0"},
    "buffers":[{"byteLength":78}],
    "bufferViews":[{"buffer":0,"byteLength":72,"byteStride":24},{"buffer":0,"byteOffset":72,"byteLength":6}],
    "accessors":[
       {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
       {"bufferView":0,"byteOffset":12,"componentType":5126,"count":3,"type":"VEC3"},
       {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}
    ],
    "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,0,0,1],"metallicFactor":0.25}}],
    "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1},"indices":2,"material":0}]}],
    "nodes":[{"translation":[2,0,0],"children":[1]},{"translation":[0,1,0],"mesh":0},{"mesh":0}],
    "scenes":[{"nodes":[0,2]}]
}"#;

fn data() -> Vec<u8> {
    let mut bin = Vec::new();
    for p in [Vec3::ZERO, Vec3::X, Vec3::Y] {
        for v in [p, Vec3::Z] {
            bin.extend(v.to_array().into_iter().flat_map(f32::to_le_bytes));
        }
    }
    bin.extend([0, 0, 1, 0, 2, 0]);
    bin
}

fn with_uri(uri: &str) -> String {
    JSON.replace(
        "\"byteLength\":78",
        &format!("\"byteLength\":78,\"uri\":\"{uri}\""),
    )
}

#[test]
fn gltf_hierarchy_keeps_instancing_and_material() {
    let source = with_uri(&format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(data())
    ));
    let scene = gltf_scene(source.as_bytes()).unwrap();
    let [a, b] = &scene.instances[..] else {
        panic!("expected two placements")
    };
    assert!(Arc::ptr_eq(&a.mesh, &b.mesh));
    assert_eq!(
        b.transform.transform_point3(Vec3::ZERO),
        Vec3::new(2., 1., 0.)
    );
    assert_eq!(a.material.albedo, Vec3::X);
    assert_eq!(a.material.metallic, 0.25);
    assert_eq!(a.mesh.normals().unwrap(), &[Vec3::Z; 3]);
    assert_eq!(a.mesh.indices(), &[[0, 1, 2]]);
    assert!(
        gltf_scene(
            source
                .replace("\"children\":[1]", "\"children\":[0]")
                .as_bytes()
        )
        .is_err()
    );
    assert!(gltf_scene(source.replace("\"count\":3", "\"count\":0").as_bytes()).is_err());
    assert!(
        gltf_scene(
            source
                .replace("\"byteStride\":24", "\"byteStride\":8")
                .as_bytes()
        )
        .is_err()
    );
}

#[test]
fn malformed_headers_and_accessors_return_errors() {
    assert!(gltf_scene(b"glTF\x02\0\0\0\0\0\0\0").is_err());
    assert!(gltf_scene(JSON.replace("\"POSITION\":0", "\"POSITION\":99").as_bytes()).is_err());
}

#[test]
fn embedded_glb_with_padded_bin() {
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2u32.to_le_bytes());
    bytes.extend([0; 4]);
    for (tag, mut chunk, pad) in [
        (b"JSON", JSON.as_bytes().to_vec(), b' '),
        (b"BIN\0", data(), 0),
    ] {
        chunk.resize(chunk.len().next_multiple_of(4), pad);
        bytes.extend((chunk.len() as u32).to_le_bytes());
        bytes.extend(tag);
        bytes.extend(chunk);
    }
    let len = bytes.len() as u32;
    bytes[8..12].copy_from_slice(&len.to_le_bytes());
    assert_eq!(gltf_scene(&bytes).unwrap().instances.len(), 2);
}

#[test]
fn host_can_supply_external_buffers_and_omit_normals_and_indices() {
    let src = with_uri("plate%20one.bin")
        .replace(",\"NORMAL\":1", "")
        .replace(",\"indices\":2", "");
    let scene = gltf_scene_with_buffers(src.as_bytes(), |path, len| {
        assert_eq!(path, "plate one.bin");
        assert_eq!(len, 78);
        Ok(data())
    })
    .unwrap();
    assert!(scene.instances[0].mesh.normals().is_none());
    assert_eq!(scene.instances[0].mesh.indices(), &[[0, 1, 2]]);
    assert!(gltf_scene_with_buffers(src.as_bytes(), |_, _| Ok(vec![])).is_err());
}

#[test]
fn gltf_primitive_materials_are_independent_of_geometry() {
    let src = with_uri("plate.bin").replace(
        "\"material\":0}",
        "\"material\":0},{\"attributes\":{\"POSITION\":0,\"NORMAL\":1},\"indices\":2}",
    );
    let scene = gltf_scene_with_buffers(src.as_bytes(), |_, _| Ok(data())).unwrap();
    assert_eq!(scene.instances.len(), 4);
    let red = &scene.instances[0];
    let white = &scene.instances[1];
    assert!(Arc::ptr_eq(&red.mesh, &white.mesh));
    assert_eq!(red.material.albedo, Vec3::X);
    assert_eq!(white.material.albedo, Vec3::ONE);
    assert_ne!(red.id, white.id);
}

#[test]
fn external_buffers_are_local_to_the_model_directory() {
    let root = std::env::temp_dir().join(format!("ironshot-import-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let path = root.join("model.gltf");
    let bin = root.join("mesh data.bin");
    let src = with_uri("mesh%20data.bin");
    assert!(gltf_scene(src.as_bytes()).is_err());
    fs::write(&path, src).unwrap();
    fs::write(&bin, data()).unwrap();
    let scene = load(&path);
    fs::remove_file(&bin).unwrap();
    fs::remove_file(&path).unwrap();
    fs::remove_dir(root).unwrap();
    assert_eq!(scene.unwrap().instances.len(), 2);
    for uri in [
        "../file",
        "input/%2e%2e/x",
        "%2Fetc",
        "a%5cb",
        "C%3a/file",
        "https://example.com",
    ] {
        assert!(buffers::relative_path(uri).is_err());
    }
}

#[test]
fn obj_uvs_are_per_corner_and_use_top_left_origin() {
    let src = "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0.25 0.75\nvt 1 0\nf 1/1 2/-1 3";
    let mesh = obj(src).unwrap();
    assert_eq!(
        mesh.uvs().unwrap(),
        &[glam::Vec2::splat(0.25), glam::Vec2::ONE, glam::Vec2::ZERO]
    );
}

const TEXTURED: &str = r#"{
    "asset":{"version":"2.0"},
    "buffers":[{"byteLength":BIN_LENGTH}],
    "bufferViews":[
        {"buffer":0,"byteLength":36},
        {"buffer":0,"byteOffset":36,"byteLength":12,"byteStride":4},
        {"buffer":0,"byteOffset":48,"byteLength":48},
        {"buffer":0,"byteOffset":96,"byteLength":IMAGE_LENGTH}
    ],
    "accessors":[
        {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
        {"bufferView":1,"componentType":5121,"count":3,"type":"VEC2","normalized":true},
        {"bufferView":2,"componentType":5126,"count":3,"type":"VEC4"}
    ],
    "images":[{"bufferView":3,"mimeType":"image/png"}],
    "textures":[{"source":0,"sampler":0}],
    "samplers":[{"wrapS":33071,"wrapT":33648,"magFilter":9728}],
    "materials":[{
       "pbrMetallicRoughness":{
           "baseColorTexture":{"index":0,"extensions":{"KHR_texture_transform":{"offset":[0.25,0]}}},
           "metallicRoughnessTexture":{"index":0}
       },
       "normalTexture":{"index":0,"scale":0.25},
       "emissiveTexture":{"index":0},"emissiveFactor":[0,0.5,0],
       "extensions":{
          "KHR_materials_ior":{"ior":1.62},
          "KHR_materials_volume":{"thicknessFactor":1,"attenuationColor":[0.25,0.5,1],"attenuationDistance":2},
          "KHR_materials_transmission":{"transmissionFactor":0.5,"transmissionTexture":{"index":0}},
          "KHR_materials_emissive_strength":{"emissiveStrength":4.0}
       }
    }],
    "meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1,"TANGENT":2},"material":0}]}],
    "nodes":[{"mesh":0},{"mesh":0,"translation":[2,0,0]}],
    "scenes":[{"nodes":[0,1]}]
}"#;

fn textured_model(image: &[u8]) -> (String, Vec<u8>) {
    let mut bin = Vec::new();
    for p in [Vec3::ZERO, Vec3::X, Vec3::Y] {
        bin.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
    }
    bin.extend([0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0]);
    for _ in 0..3 {
        bin.extend([1f32, 0., 0., 1.].into_iter().flat_map(f32::to_le_bytes));
    }
    bin.extend(image);
    let json = TEXTURED
        .replace("BIN_LENGTH", &bin.len().to_string())
        .replace("IMAGE_LENGTH", &image.len().to_string());
    (json, bin)
}

fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
    gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: json.as_bytes().into(),
        bin: Some(bin.into()),
    }
    .to_vec()
    .unwrap()
}

fn encoded_image(fmt: image::ImageFormat, width: u32) -> Vec<u8> {
    let rgb = image::RgbImage::from_pixel(width, 1, image::Rgb([128, 64, 255]));
    let mut cursor = std::io::Cursor::new(Vec::new());
    rgb.write_to(&mut cursor, fmt).unwrap();
    cursor.into_inner()
}

#[test]
fn glb_png_maps_share_storage_and_preserve_factors() {
    use crate::texture::{Filter, Wrap};
    let (json, bin) = textured_model(&encoded_image(image::ImageFormat::Png, 1));
    let scene = gltf_scene(&glb(&json, &bin)).unwrap();
    scene.validate().unwrap();
    let [a, b] = &scene.instances[..] else {
        panic!("expected two placements")
    };
    assert_eq!(
        a.mesh.uvs().unwrap(),
        &[glam::Vec2::ZERO, glam::Vec2::X, glam::Vec2::Y]
    );
    assert_eq!(
        a.mesh.tangents().unwrap(),
        &[glam::Vec4::new(1., 0., 0., 1.); 3]
    );
    let maps = a.textures.as_ref().unwrap();
    assert!(Arc::ptr_eq(maps, b.textures.as_ref().unwrap()));
    let color = maps.base_color.as_ref().unwrap();
    assert_eq!(
        (color.wrap_u, color.wrap_v, color.filter),
        (Wrap::Clamp, Wrap::Mirror, Filter::Nearest)
    );
    assert_eq!(color.transform.translation.x, 0.25);
    let normal = maps.normal.as_ref().unwrap();
    assert!(std::ptr::eq(color.texture.rgba(), normal.texture.rgba()));
    assert_eq!(maps.normal_scale, 0.25);
    let (m, n) = a.surface(0, Vec3::X, Vec3::Z);
    assert!(
        m.albedo
            .abs_diff_eq(crate::shading::srgb([128, 64, 255]), 1e-6)
    );
    assert_eq!(m.base_ior, 1.62);
    assert!(
        m.transmittance(2.0)
            .abs_diff_eq(Vec3::new(0.25, 0.5, 1.), 1e-6)
    );
    assert_eq!(m.metallic, 1.);
    assert!((m.roughness - 64. / 255.).abs() < 1e-6);
    assert!((m.transmission - 0.5 * 128. / 255.).abs() < 1e-6);
    assert!(m.emission.abs_diff_eq(Vec3::Y * (2. * m.albedo.y), 1e-6));
    assert!(n.y < -0.1 && n.z > 0.95);
}

#[test]
fn thin_materials_and_infinite_attenuation_distance_are_clear() {
    let (json, bin) = textured_model(&encoded_image(image::ImageFormat::Png, 1));
    for doc in [
        json.replace("\"thicknessFactor\":1", "\"thicknessFactor\":0"),
        json.replace(",\"attenuationDistance\":2", ""),
    ] {
        let scene = gltf_scene(&glb(&doc, &bin)).unwrap();
        assert_eq!(scene.instances[0].material.absorption, Vec3::ZERO);
    }
    let invalid = json.replace("\"attenuationDistance\":2", "\"attenuationDistance\":0");
    assert!(gltf_scene(&glb(&invalid, &bin)).is_err());
}

#[test]
fn jpeg_data_uri_uses_no_external_resources() {
    let jpeg = encoded_image(image::ImageFormat::Jpeg, 2);
    let (json, bin) = textured_model(&[0]);
    let src = json
        .replace(
            "\"bufferView\":3,\"mimeType\":\"image/png\"",
            &format!(
                "\"uri\":\"data:image/jpeg;base64,{}\"",
                STANDARD.encode(jpeg)
            ),
        )
        .replace(
            "\"byteLength\":97",
            &format!(
                "\"byteLength\":97,\"uri\":\"data:application/octet-stream;base64,{}\"",
                STANDARD.encode(bin)
            ),
        );
    let scene = gltf_scene(src.as_bytes()).unwrap();
    let maps = scene.instances[0].textures.as_ref().unwrap();
    assert_eq!(maps.normal.as_ref().unwrap().texture.width(), 2);
    assert!(gltf_scene(src.replace("image/jpeg", "image/png").as_bytes()).is_err());
}

#[test]
fn external_images_require_a_file_path_and_stay_within_the_model_directory() {
    let (json, bin) = textured_model(&[0]);
    let json = json.replace(
        "\"bufferView\":3,\"mimeType\":\"image/png\"",
        "\"uri\":\"plate%20finish.png\"",
    );
    assert!(gltf_scene(&glb(&json, &bin)).is_err());
    let root = std::env::temp_dir().join(format!("ironshot-image-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let model = root.join("model.glb");
    let image = root.join("plate finish.png");
    fs::write(&model, glb(&json, &bin)).unwrap();
    fs::write(&image, encoded_image(image::ImageFormat::Png, 3)).unwrap();
    let loaded = load(&model);
    fs::write(
        &model,
        glb(&json.replace("plate%20finish.png", "../plate.png"), &bin),
    )
    .unwrap();
    let outside = load(&model);
    fs::remove_file(image).unwrap();
    fs::remove_file(model).unwrap();
    fs::remove_dir(root).unwrap();
    let scene = loaded.unwrap();
    let maps = scene.instances[0].textures.as_ref().unwrap();
    assert_eq!(maps.base_color.as_ref().unwrap().texture.width(), 3);
    assert!(matches!(outside, Err(ImportError::InvalidUri)));
}

#[test]
fn glb_invalid_images_and_uvs_return_errors() {
    let (json, bin) = textured_model(&encoded_image(image::ImageFormat::Png, 1));
    for bad in [
        json.replace("\"byteOffset\":96", "\"byteOffset\":9000"),
        json.replace(",\"mimeType\":\"image/png\"", ""),
        json.replace(",\"TEXCOORD_0\":1", ""),
        json.replace("\"normalized\":true", "\"normalized\":false"),
        json.replace("\"TANGENT\":2", "\"TANGENT\":1"),
    ] {
        assert!(gltf_scene(&glb(&bad, &bin)).is_err());
    }
    let (json, bin) = textured_model(&encoded_image(image::ImageFormat::Png, 8193));
    assert!(gltf_scene(&glb(&json, &bin)).is_err());
}

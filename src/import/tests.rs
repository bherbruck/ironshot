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
    let root = std::env::temp_dir().join(format!("bloodshot-import-{}", std::process::id()));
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

use super::*;
use crate::{
    Instance, Material, Mesh, import,
    texture::{Filter, Texture, TextureMap, TextureSet, Wrap},
};
use glam::{Affine2, Quat, Vec2, Vec3, Vec4};

fn plate() -> Mesh {
    Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]])
        .unwrap()
        .with_faces(vec![32])
        .unwrap()
        .with_normals(vec![Vec3::Z; 3])
        .unwrap()
        .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::Y])
        .unwrap()
        .with_tangents(vec![Vec4::new(1., 0., 0., 1.); 3])
        .unwrap()
}

fn unpack(bytes: &[u8]) -> Value {
    let glb = gltf::binary::Glb::from_slice(bytes).unwrap();
    assert_eq!(glb.header.length as usize, bytes.len());
    let json: Value = serde_json::from_slice(&glb.json).unwrap();
    let length = json["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
    assert_eq!(glb.bin.unwrap().len(), length.next_multiple_of(4));
    assert!(json["buffers"][0].get("uri").is_none());
    for view in json["bufferViews"].as_array().unwrap() {
        let start = view["byteOffset"].as_u64().unwrap() as usize;
        let size = view["byteLength"].as_u64().unwrap() as usize;
        assert!(start.is_multiple_of(4));
        assert!(start + size <= length);
    }
    json
}

#[test]
fn current_pose_preserves_parts_and_shares_geometry_across_finishes() {
    let mut scene = Scene::default();
    let mesh = Arc::new(plate());
    let item = Instance::new(mesh, Material::steel());
    scene.push(item.clone());
    scene.instances[0].visible = false;
    let transform = Mat4::from_scale_rotation_translation(
        Vec3::new(1., 2., 3.),
        Quat::from_rotation_x(0.5),
        Vec3::new(1., 3., 5.),
    );
    scene.push(item.clone().with_transform(transform));
    scene.push(item.clone());
    scene.push(Instance::new(item.mesh, Material::copper()));
    let bytes = glb(&scene).unwrap();
    assert_eq!(bytes, glb(&scene).unwrap());
    let doc = unpack(&bytes);
    assert_eq!(doc["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(doc["nodes"][0]["name"], "Ironshot 2");
    assert_eq!(doc["nodes"][0]["extras"]["ironshot_id"], 2);
    assert_eq!(
        doc["meshes"][0]["primitives"][0]["extras"]["faceIds"],
        json!([32])
    );
    assert_eq!(doc["meshes"].as_array().unwrap().len(), 2);
    assert_eq!(doc["accessors"].as_array().unwrap().len(), 5);
    assert_eq!(doc["materials"].as_array().unwrap().len(), 2);
    let loaded = import::gltf_scene(&bytes).unwrap();
    let [a, b, c] = &loaded.instances[..] else {
        panic!("missing parts")
    };
    assert!(Arc::ptr_eq(&a.mesh, &b.mesh) && Arc::ptr_eq(&a.mesh, &c.mesh));
    assert_eq!(a.transform, transform);
    assert_eq!(a.mesh.uvs(), plate().uvs());
    assert_eq!(a.mesh.normals(), plate().normals());
    assert_eq!(a.mesh.tangents(), plate().tangents());
    assert_eq!(a.material.albedo, Material::steel().albedo);
    assert_eq!(c.material.albedo, Material::copper().albedo);
}

#[test]
fn textured_glass_embeds_one_png_and_reconstructs_surface() {
    let mut scene = Scene::default();
    let texture = Texture::from_rgba8(2, 1, vec![30, 90, 200, 255, 130, 240, 255, 255]).unwrap();
    let data = TextureMap {
        filter: Filter::Nearest,
        wrap_u: Wrap::Mirror,
        wrap_v: Wrap::Clamp,
        ..TextureMap::new(texture)
    };
    let mut color = data.clone();
    color.transform =
        Affine2::from_scale_angle_translation(Vec2::new(-1., 2.), 0.15, Vec2::new(0.8, 0.3));
    let maps = TextureSet {
        base_color: Some(color),
        metallic_roughness: Some(data.clone()),
        normal: Some(data.clone()),
        normal_scale: 0.5,
        emission: Some(data.clone()),
        transmission: Some(data),
    };
    let material = Material {
        metallic: 0.2,
        absorption: Vec3::new(0.25, 1., 0.),
        emission: Vec3::new(2., 1., 4.),
        clearcoat: 0.8,
        ..Material::glass()
    };
    scene.push(Instance::new(plate(), material).with_textures(maps));
    let bytes = glb(&scene).unwrap();
    let doc = unpack(&bytes);
    assert_eq!(doc["images"].as_array().unwrap().len(), 1);
    assert_eq!(doc["images"][0]["mimeType"], "image/png");
    assert!(doc["images"][0].get("uri").is_none());
    assert_eq!(doc["textures"].as_array().unwrap().len(), 1);
    assert!(doc["materials"][0]["extensions"]["KHR_materials_clearcoat"].is_object());
    let loaded = import::gltf_scene(&bytes).unwrap();
    let sample = |s: &Scene| s.instances[0].surface(0, Vec3::new(0.3, 0.4, 0.3), Vec3::Z);
    let (before, n0) = sample(&scene);
    let (after, n1) = sample(&loaded);
    assert!(n0.abs_diff_eq(n1, 1e-6));
    assert_eq!(before.albedo, after.albedo);
    assert_eq!(before.emission, after.emission);
    assert_eq!(before.roughness, after.roughness);
    assert_eq!(before.metallic, after.metallic);
    assert_eq!(before.base_ior, after.base_ior);
    assert_eq!(before.transmission, after.transmission);
    assert!(before.absorption.abs_diff_eq(after.absorption, 1e-5));
}

#[test]
fn mirrored_shear_bakes_winding_normals_and_tangents() {
    let mut m = Mat4::from_scale(Vec3::new(-1., 2., 3.));
    m.x_axis.z = 0.5;
    m.w_axis.x = 4.;
    let mut scene = Scene::default();
    scene.push(Instance::new(plate(), Material::default()).with_transform(m));
    let loaded = import::gltf_scene(&glb(&scene).unwrap()).unwrap();
    assert_eq!(loaded.instances[0].transform, Mat4::IDENTITY);
    let mesh = &loaded.instances[0].mesh;
    let [a, b, c] = mesh.indices()[0].map(|i| mesh.positions()[i as usize]);
    assert_eq!(a, m.transform_point3(Vec3::ZERO));
    assert_eq!(b, m.transform_point3(Vec3::Y));
    assert_eq!(c, m.transform_point3(Vec3::X));
    let n = mesh.normals().unwrap()[0];
    assert!((b - a).cross(c - a).normalize().dot(n) > 0.99999);
    let t = mesh.tangents().unwrap()[0];
    assert_eq!(t.w, -1.);
    assert!(n.dot(t.truncate()).abs() < 1e-6);
}

#[test]
fn wide_indices_preserve_vertex_65535() {
    let mut points = vec![Vec3::ZERO; 65536];
    points[1] = Vec3::X;
    points[65535] = Vec3::Y;
    let mut scene = Scene::default();
    let mesh = Mesh::new(points, vec![[0, 1, 65535]]).unwrap();
    scene.push(Instance::new(mesh, Material::default()));
    let bytes = glb(&scene).unwrap();
    let loaded = import::gltf_scene(&bytes).unwrap();
    assert_eq!(loaded.instances[0].mesh.indices(), &[[0, 1, 65535]]);
}

#[test]
fn invalid_or_hidden_scenes_do_not_produce_files() {
    let mut scene = Scene::default();
    assert!(matches!(glb(&scene), Err(ExportError::Empty)));
    scene.push(Instance::new(plate(), Material::default()));
    scene.instances[0].visible = false;
    assert!(matches!(glb(&scene), Err(ExportError::Empty)));
    scene.instances[0].visible = true;
    scene.instances[0].transform = Mat4::ZERO;
    assert!(matches!(glb(&scene), Err(ExportError::Scene(_))));
}

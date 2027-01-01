#![cfg(feature = "import")]

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ironshot::{
    export,
    glam::{Vec2, Vec3},
    import::{self, ImportError},
    texture::{Filter, Texture, TextureMap, TextureSet, Wrap},
};
use serde_json::{Value, json};
use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2};

fn triangle(extensions: Value) -> Value {
    let mut data = Vec::new();
    let mut floats = |v: &[f32]| data.extend(v.iter().flat_map(|x| x.to_le_bytes()));
    for p in [Vec3::ZERO, Vec3::X, Vec3::Y] {
        floats(&p.to_array());
        floats(&Vec3::Z.to_array());
        floats(&[1., 0., 0., -1.]);
        floats(&[p.x, 1. - p.y]);
    }
    floats(&[0., 1.]);
    floats(&[0., 0., 0., 1., 0., 0., FRAC_1_SQRT_2, FRAC_1_SQRT_2]);
    let used: Vec<_> = extensions.as_object().unwrap().keys().collect();
    json!({
        "asset":{"version":"2.0"},
        "extensionsUsed":used,
        "buffers":[{"byteLength":data.len(),"uri":format!("data:application/octet-stream;base64,{}",STANDARD.encode(&data))}],
        "bufferViews":[{"buffer":0,"byteLength":144,"byteStride":48},{"buffer":0,"byteOffset":144,"byteLength":8},{"buffer":0,"byteOffset":152,"byteLength":32}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":0,"byteOffset":12,"componentType":5126,"count":3,"type":"VEC3"},
            {"bufferView":0,"byteOffset":24,"componentType":5126,"count":3,"type":"VEC4"},
            {"bufferView":0,"byteOffset":40,"componentType":5126,"count":3,"type":"VEC2"},
            {"bufferView":1,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[1]},
            {"bufferView":2,"componentType":5126,"count":2,"type":"VEC4"}
        ],
        "materials":[{"pbrMetallicRoughness":{"metallicFactor":0,"roughnessFactor":0.36},"extensions":extensions}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"TANGENT":2,"TEXCOORD_0":3},"material":0}]}],
        "nodes":[{"mesh":0},{"mesh":0,"scale":[-1,1,1]}],
        "animations":[{"channels":[{"sampler":0,"target":{"node":0,"path":"rotation"}}],"samplers":[{"input":4,"output":5}]}],
        "scenes":[{"nodes":[0,1]}]
    })
}

fn bytes(doc: &Value) -> Vec<u8> {
    serde_json::to_vec(doc).unwrap()
}

#[test]
fn layered_reflection_and_required_extensions_round_trip() {
    let mut doc = triangle(json!({
        "KHR_materials_clearcoat":{"clearcoatFactor":0.75,"clearcoatRoughnessFactor":0.12},
        "KHR_materials_specular":{"specularFactor":0.25},
        "KHR_materials_ior":{"ior":1.5}
    }));
    doc["extensionsRequired"] = doc["extensionsUsed"].clone();
    let scene = import::gltf_scene(&bytes(&doc)).unwrap();
    let m = scene.instances[0].material;
    assert_eq!((m.clearcoat, m.coat_roughness), (0.75, 0.12));
    assert!(m.f0().abs_diff_eq(Vec3::splat(0.01), 1e-6));
    let mut base = m;
    base.clearcoat = 0.;
    let peak = |m: ironshot::Material| m.brdf(Vec3::Z, Vec3::Z, Vec3::Z).x;
    assert!(peak(m) > peak(base));
    let saved = export::glb(&scene).unwrap();
    let reloaded = import::gltf_scene(&saved).unwrap();
    assert_eq!(m, reloaded.instances[0].material);
}

#[test]
fn brushed_axis_follows_tangent_handedness_and_seek() {
    let doc = triangle(
        json!({"KHR_materials_anisotropy":{"anisotropyStrength":0.8,"anisotropyRotation":FRAC_PI_2}}),
    );
    let (mut scene, clip) = import::gltf_animated(&bytes(&doc), 0).unwrap();
    let axis = |scene: &ironshot::Scene, i: usize| scene.instances[i].material.tangent;
    assert!(axis(&scene, 0).abs_diff_eq(-Vec3::Y, 1e-5));
    assert!(axis(&scene, 1).abs_diff_eq(-Vec3::Y, 1e-5));
    let m = scene.instances[0].material;
    assert_eq!(m.anisotropy, 0.8);
    let value = |dir: Vec3| m.brdf(Vec3::Z, Vec3::Z, (Vec3::Z + dir).normalize()).x;
    assert!(value(Vec3::Y) > value(Vec3::X));
    clip.try_pose(&mut scene, 1.).unwrap();
    assert!(axis(&scene, 0).abs_diff_eq(Vec3::X, 1e-5));
    clip.try_pose(&mut scene, 0.).unwrap();
    assert!(axis(&scene, 0).abs_diff_eq(-Vec3::Y, 1e-5));
}

#[test]
fn dispersion_preserves_refraction_and_volume() {
    let mut doc = triangle(json!({
        "KHR_materials_transmission":{"transmissionFactor":0.95},
        "KHR_materials_specular":{"specularFactor":0.45},
        "KHR_materials_ior":{"ior":1.6},
        "KHR_materials_dispersion":{"dispersion":0.5},
        "KHR_materials_volume":{"thicknessFactor":1,"attenuationDistance":1,"attenuationColor":[1,0.5,1]}
    }));
    doc["extensionsRequired"] = json!(["KHR_materials_dispersion", "KHR_materials_volume"]);
    let scene = import::gltf_scene(&bytes(&doc)).unwrap();
    let m = scene.instances[0].material;
    assert_eq!((m.base_ior, m.abbe), (1.6, 40.));
    assert!(m.ior_at(486.) > m.ior_at(656.));
    assert!(
        m.transmittance(1.)
            .abs_diff_eq(Vec3::new(1., 0.5, 1.), 1e-6)
    );
    doc["materials"][0]["extensions"]["KHR_materials_dispersion"]["dispersion"] = json!(0.);
    assert_eq!(
        import::gltf_scene(&bytes(&doc)).unwrap().instances[0]
            .material
            .abbe,
        0.
    );
}

#[test]
fn normal_transform_and_sampler_survive_binary_export() {
    let mut scene = import::gltf_scene(&bytes(&triangle(json!({})))).unwrap();
    let mut map = TextureMap::new(
        Texture::from_rgba8(2, 1, vec![255, 128, 255, 255, 128, 255, 255, 255]).unwrap(),
    );
    map.transform = ironshot::glam::Affine2::from_scale_angle_translation(
        Vec2::new(2., 1.),
        FRAC_PI_2,
        Vec2::new(0.75, 0.),
    );
    map.filter = Filter::Nearest;
    map.wrap_u = Wrap::Clamp;
    scene.instances[0].textures = Some(
        TextureSet {
            normal: Some(map),
            ..Default::default()
        }
        .into(),
    );
    let reloaded = import::gltf_scene(&export::glb(&scene).unwrap()).unwrap();
    let sample = |scene: &ironshot::Scene| scene.instances[0].surface(0, Vec3::Z, Vec3::Z).1;
    assert!(sample(&scene).y < -0.65);
    assert!(sample(&scene).abs_diff_eq(sample(&reloaded), 1e-5));
}

#[test]
fn rejects_invalid_factors_and_required_maps_before_io() {
    for extensions in [
        json!({"KHR_materials_clearcoat":{"clearcoatFactor":1.005}}),
        json!({"KHR_materials_clearcoat":{"clearcoatRoughnessFactor":-1}}),
        json!({"KHR_materials_clearcoat":{"clearcoatTexture":{"index":99}}}),
        json!({"KHR_materials_anisotropy":{"anisotropyStrength":-0.1}}),
        json!({"KHR_materials_anisotropy":{"anisotropyRotation":"pi"}}),
        json!({"KHR_materials_specular":{"specularFactor":1.1}}),
        json!({"KHR_materials_specular":{"specularColorFactor":[1,1]}}),
        json!({"KHR_materials_dispersion":{"dispersion":-1}}),
    ] {
        let doc = triangle(extensions);
        assert!(matches!(
            import::gltf_scene(&bytes(&doc)),
            Err(ImportError::Property(_))
        ));
    }

    let mut doc = triangle(
        json!({"KHR_materials_clearcoat":{"clearcoatFactor":0.6,"clearcoatTexture":{"index":0}}}),
    );
    doc["textures"] = json!([{"source":0}]);
    doc["images"] = json!([{"uri":"unused.png"}]);
    let scene = import::gltf_scene(&bytes(&doc)).unwrap();
    assert_eq!(scene.instances[0].material.clearcoat, 0.6);
    doc["buffers"][0]["uri"] = json!("data.bin");
    for key in ["KHR_materials_clearcoat", "UNKNOWN_material_property"] {
        doc["extensionsRequired"] = json!([key]);
        let err =
            import::gltf_scene_with_buffers(&bytes(&doc), |_, _| panic!("unexpected buffer read"))
                .unwrap_err();
        assert!(matches!(&err,ImportError::UnsupportedExtension(name) if name.contains(key)));
    }
}

#[test]
fn preview_lobe_rotates_with_brushed_axis() {
    use ironshot::{Camera, DirectionalLight, Frame, Rasterizer};
    let center = Vec3::new(0.25, 0.25, 0.0);
    let cam = Camera {
        eye: center + Vec3::Z,
        target: center,
        up: Vec3::Y,
        ..Default::default()
    };
    let render = |rotation: f32| {
        let doc = triangle(
            json!({"KHR_materials_anisotropy":{"anisotropyStrength":0.86,"anisotropyRotation":rotation}}),
        );
        let mut scene = import::gltf_scene(&bytes(&doc)).unwrap();
        scene.lighting.lights = vec![DirectionalLight::new(Vec3::new(0.45, 0., 1.), Vec3::ONE)];
        let mut frame = Frame::new(31, 31).unwrap();
        frame.enable_linear();
        Rasterizer::default().render(&scene, &cam, &mut frame);
        assert_eq!(frame.pick(15, 15).unwrap().id, scene.instances[0].id);
        frame.linear().unwrap()[15 * 31 + 15].x
    };
    assert!(render(0.) > render(FRAC_PI_2));
}

#[test]
fn exporter_includes_volume_for_clear_dispersive_glass_and_restores_extras() {
    let mut scene = import::gltf_scene(&bytes(&triangle(json!({})))).unwrap();
    let m = ironshot::Material {
        abbe: 50.,
        anisotropy: -0.7,
        tangent: Vec3::Y,
        coat_ior: 1.4,
        phase_g: -0.3,
        scattering: 0.025,
        subsurface: 0.12,
        ..ironshot::Material::glass()
    };
    scene.instances[0].material = m;
    let bytes = export::glb(&scene).unwrap();
    let binary = gltf::binary::Glb::from_slice(&bytes).unwrap();
    let doc: Value = serde_json::from_slice(&binary.json).unwrap();
    let extensions = &doc["materials"][0]["extensions"];
    assert_eq!(extensions["KHR_materials_volume"]["thicknessFactor"], 1.0);
    assert!(
        (extensions["KHR_materials_dispersion"]["dispersion"]
            .as_f64()
            .unwrap()
            - 0.4)
            .abs()
            < 1e-6
    );
    let loaded = import::gltf_scene(&bytes).unwrap();
    assert_eq!(loaded.instances[0].material, m);
}

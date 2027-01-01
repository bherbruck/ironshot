#![cfg(feature = "import")]

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ironshot::{
    Camera, Frame, Lighting, Projection, Rasterizer, Scene,
    export::{self, TransformClip},
    glam::{Quat, Vec3, vec3},
    import::{self, GltfOptions, GltfScene, ImportError},
};
use serde_json::{Value, json};

fn model() -> Value {
    // A square and a camera rail moving under a non-uniformly scaled parent.
    let bytes = [
        -1.5f32, -1.5, 0., 1.5, -1.5, 0., 1.5, 1.5, 0., -1.5, -1.5, 0., 1.5, 1.5, 0., -1.5, 1.5,
        0., 0., 1., 0., 0., 0., 2., 0., 0.,
    ]
    .into_iter()
    .chain(Quat::IDENTITY.to_array())
    .chain(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2).to_array())
    .flat_map(f32::to_le_bytes)
    .collect::<Vec<_>>();
    let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    json!({
        "asset":{"version":"2.0"},
        "extensionsUsed":["KHR_lights_punctual"],"extensionsRequired":["KHR_lights_punctual"],
        "extensions":{"KHR_lights_punctual":{"lights":[
            {"type":"directional","color":[0.5,0.25,0],"intensity":4},
            {"type":"point","color":[0,1,0],"intensity":3,"range":8},
            {"type":"spot","color":[0,0,1],"intensity":32,"spot":{"innerConeAngle":0.05,"outerConeAngle":0.25}}
        ]}},
        "buffers":[{"byteLength":bytes.len(),"uri":format!("data:application/octet-stream;base64,{}",STANDARD.encode(bytes))}],
        "bufferViews":[{"buffer":0,"byteLength":136}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":6,"min":[-1.5,-1.5,0],"max":[1.5,1.5,0]},
            {"bufferView":0,"byteOffset":72,"componentType":5126,"type":"SCALAR","count":2,"min":[0],"max":[1]},
            {"bufferView":0,"byteOffset":80,"componentType":5126,"type":"VEC3","count":2},
            {"bufferView":0,"byteOffset":104,"componentType":5126,"type":"VEC4","count":2}
        ],
        "materials":[{"pbrMetallicRoughness":{"metallicFactor":0}}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
        "cameras":[
            {"type":"perspective","name":"Shared","perspective":{"yfov":0.92,"znear":0.1}},
            {"type":"orthographic","name":"Plan","orthographic":{"xmag":2,"ymag":1.5,"znear":0,"zfar":15}}
        ],
        "nodes":[
            {"mesh":0},
            {"scale":[1,1,2],"children":[2,3,4,5,6]},
            {"camera":0,"name":"Hero","translation":[0,0,2],"extensions":{"KHR_lights_punctual":{"light":2}}},
            {"camera":1,"translation":[0,0,2],"rotation":rotation.to_array()},
            {"extensions":{"KHR_lights_punctual":{"light":0}}},
            {"translation":[0,1,1],"extensions":{"KHR_lights_punctual":{"light":1}}},
            {"camera":0,"translation":[2,0,2]}
        ],
        "scenes":[{"name":"Bare","nodes":[0]},{"name":"Stage","nodes":[0,1]}],
        "scene":1,
        "animations":[{"samplers":[{"input":1,"output":2},{"input":1,"output":3}],
            "channels":[{"sampler":0,"target":{"node":1,"path":"translation"}},
                {"sampler":1,"target":{"node":1,"path":"rotation"}}]}]
    })
}

fn load(doc: &Value) -> Result<GltfScene, ImportError> {
    GltfOptions {
        clip: Some(0),
        ..Default::default()
    }
    .from_slice(&serde_json::to_vec(doc).unwrap())
}
fn close(a: Vec3, b: Vec3) {
    assert!(a.abs_diff_eq(b, 1e-5), "{a} vs {b}");
}
fn draw(scene: &Scene, camera: &Camera) -> Frame {
    let mut frame = Frame::new(101, 101).unwrap();
    frame.enable_linear();
    Rasterizer::default().render(scene, camera, &mut frame);
    frame
}

#[test]
fn select_scene_and_resolve_placed_cameras() {
    let doc = model();
    let bytes = serde_json::to_vec(&doc).unwrap();
    let selected = GltfOptions {
        scene: Some(0),
        clip: None,
    }
    .from_slice(&bytes)
    .unwrap();
    assert_eq!(selected.name.as_deref(), Some("Bare"));
    assert!(!selected.has_lighting);
    assert!(selected.cameras.is_empty());
    assert_eq!(selected.scene.lighting, Lighting::default());

    let placed = load(&doc).unwrap();
    assert_eq!(placed.name.as_deref(), Some("Stage"));
    assert!(placed.has_lighting);
    assert_eq!(placed.index, 1);
    assert_eq!(placed.cameras.len(), 3);
    let hero = &placed.cameras[0];
    assert_eq!(hero.name.as_deref(), Some("Hero"));
    assert_eq!(
        hero.camera.projection,
        Projection::Perspective { fov_y: 0.92 }
    );
    assert_eq!(hero.aspect_ratio, None);
    assert_eq!(hero.camera.near, 0.1);
    assert!(hero.camera.far >= 1.0e9);
    close(hero.camera.eye, Vec3::Z * 4.);
    close(hero.camera.forward(), Vec3::NEG_Z);
    let plan = &placed.cameras[1];
    assert_eq!(plan.name.as_deref(), Some("Plan"));
    assert_eq!(plan.aspect_ratio, Some(4. / 3.));
    assert_eq!(
        plan.camera.projection,
        Projection::Orthographic { height: 3. }
    );
    assert!(plan.camera.is_valid());
    close(plan.camera.up, Vec3::NEG_X);
    let other = &placed.cameras[2];
    assert_eq!(other.name.as_deref(), Some("Shared"));
    close(other.camera.eye, vec3(2., 0., 4.));
    assert!(matches!(
        GltfOptions {
            scene: Some(9),
            clip: None
        }
        .from_slice(&bytes),
        Err(ImportError::Scene {
            requested: 9,
            available: 2
        })
    ));
    assert!(matches!(
        placed.motion.unwrap().camera_at(3, 0.),
        Err(ImportError::Camera {
            requested: 3,
            available: 3
        })
    ));
}

#[test]
fn standalone_rig_survives_json_only_glb_and_camera_animation() {
    let mut asset = load(&model()).unwrap();
    asset.scene.instances.clear();
    let bytes = export::glb_with_cameras(&asset.scene, &asset.cameras).unwrap();
    let doc = gltf::Gltf::from_slice(&bytes).unwrap();
    assert!(doc.blob.is_none());
    let mut rig = GltfOptions::default().from_slice(&bytes).unwrap();
    assert!(rig.scene.instances.is_empty());
    assert!(rig.has_lighting);
    let mut clip = TransformClip::new_with_cameras(&rig.scene, &rig.cameras, 24).unwrap();
    rig.cameras[0].camera = rig.cameras[0].camera.pan(Vec3::Y);
    clip.push_with_cameras(&rig.scene, &rig.cameras).unwrap();
    let bytes = clip.glb().unwrap();
    let (_, motion) = import::gltf_animated(&bytes, 0).unwrap();
    close(motion.camera_at(0, 1. / 24.).unwrap().eye, vec3(0., 1., 4.));
}

#[test]
fn cpu_raster_and_legacy_loader_use_authored_lights() {
    let bytes = serde_json::to_vec(&model()).unwrap();
    let scene = import::gltf_scene(&bytes).unwrap();
    let camera = GltfOptions::default().from_slice(&bytes).unwrap().cameras[0].camera;
    let lights = &scene.lighting;
    assert_eq!(lights.ambient, Vec3::ZERO);
    assert_eq!(lights.lights.len(), 1);
    assert_eq!(lights.punctual.len(), 2);
    close(lights.lights[0].direction, Vec3::Z);
    close(lights.lights[0].radiance, vec3(2., 1., 0.));
    close(lights.punctual[1].position, vec3(0., 1., 2.));
    assert_eq!(lights.punctual[1].range, Some(8.));
    let spot = lights.punctual[0].spot.unwrap();
    close(spot.direction, Vec3::NEG_Z);
    assert_eq!((spot.inner, spot.outer), (0.05, 0.25));
    let frame = draw(&scene, &camera);
    let linear = frame.linear().unwrap();
    let center = linear[50 * 101 + 50];
    assert!(center.min_element() > 0.3);
    assert!(linear[50 * 101 + 82].z < 1e-6);
    let mut no_point = scene.clone();
    no_point.lighting.punctual.pop();
    assert!(draw(&no_point, &camera).linear().unwrap()[50 * 101 + 50].y < center.y);
}

#[test]
fn moving_parent_updates_lights_and_cameras_on_absolute_seek() {
    let mut asset = load(&model()).unwrap();
    let initial = draw(&asset.scene, &asset.cameras[0].camera);
    asset.try_pose(1.).unwrap();
    let camera = asset.cameras[0].camera;
    close(camera.eye, Vec3::X * 6.);
    close(camera.forward(), Vec3::NEG_X);
    let lighting = &asset.scene.lighting;
    close(lighting.lights[0].direction, Vec3::X);
    close(lighting.punctual[0].position, camera.eye);
    close(
        lighting.punctual[0].spot.unwrap().direction,
        camera.forward(),
    );
    close(lighting.punctual[1].position, vec3(4., 1., 0.));
    let mid = asset.motion.as_ref().unwrap().camera_at(0, 0.5).unwrap();
    asset.try_pose(0.5).unwrap();
    assert_eq!(asset.cameras[0].camera, mid);
    asset.try_pose(0.).unwrap();
    assert_eq!(
        initial.rgba(),
        draw(&asset.scene, &asset.cameras[0].camera).rgba()
    );

    let clip = asset.motion.as_mut().unwrap();
    clip.set_lights_enabled(false);
    clip.try_pose(&mut asset.scene, 1.).unwrap();
    close(asset.scene.lighting.lights[0].direction, Vec3::Z);
    clip.set_lights_enabled(true);
    clip.try_pose(&mut asset.scene, 1.).unwrap();
    close(asset.scene.lighting.lights[0].direction, Vec3::X);
    clip.unbind_lights();
    asset.scene.lighting = Lighting::default();
    asset.try_pose(1.).unwrap();
    assert_eq!(asset.scene.lighting, Lighting::default());
    close(asset.cameras[0].camera.eye, Vec3::X * 6.);
}

#[test]
fn malformed_projections_and_lights_are_errors() {
    let mut doc = model();
    doc["cameras"][0]["type"] = json!("orthographic");
    assert!(load(&doc).is_err());
    doc = model();
    doc["cameras"][0]["perspective"]["aspectRatio"] = json!(0.);
    assert!(load(&doc).is_err());
    doc = model();
    doc["nodes"][4]["extensions"]["KHR_lights_punctual"]["light"] = json!(99);
    assert!(load(&doc).is_err());
    doc = model();
    doc["extensions"]["KHR_lights_punctual"]["lights"][2]["spot"] = Value::Null;
    assert!(load(&doc).is_err());
    for (property, value) in [
        ("spot", json!({"innerConeAngle":0.5,"outerConeAngle":0.5})),
        ("range", json!(-1)),
        ("color", json!([1, 2, 3])),
        ("intensity", json!(-1)),
    ] {
        let mut doc = model();
        doc["extensions"]["KHR_lights_punctual"]["lights"][2][property] = value;
        assert!(load(&doc).is_err());
    }
}

#[test]
fn still_round_trip_preserves_optics_and_light_payloads() {
    let mut model = load(&model()).unwrap();
    model.cameras[0].camera.lens_radius = 0.01;
    model.cameras[0].camera.focus_distance = Some(3.5);
    model.scene.lighting.ambient = Vec3::splat(0.12);
    model.scene.lighting.exposure = -0.6;
    let bytes = export::glb_with_cameras(&model.scene, &model.cameras).unwrap();
    gltf::Gltf::from_slice(&bytes).unwrap();
    let decoded = GltfOptions::default().from_slice(&bytes).unwrap();
    assert_eq!(decoded.scene.lighting, model.scene.lighting);
    for (a, b) in decoded.cameras.iter().zip(&model.cameras) {
        assert_eq!(a.name, b.name);
        assert_eq!(a.camera.projection, b.camera.projection);
        assert_eq!(a.aspect_ratio, b.aspect_ratio);
        assert_eq!(a.camera.focus_distance, b.camera.focus_distance);
        assert_eq!(a.camera.lens_radius, b.camera.lens_radius);
        close(a.camera.eye, b.camera.eye);
        close(a.camera.forward(), b.camera.forward());
        close(a.camera.up, b.camera.up);
    }
    model.scene.lighting.lights.clear();
    model.scene.lighting.punctual.clear();
    let bytes = export::glb_with_cameras(&model.scene, &[]).unwrap();
    assert_eq!(
        import::gltf_scene(&bytes).unwrap().lighting,
        model.scene.lighting
    );
}

#[test]
fn rigid_clip_supports_camera_only_motion_and_rejects_varying_light_settings() {
    let mut asset = load(&model()).unwrap();
    let mut clip = TransformClip::new_with_cameras(&asset.scene, &asset.cameras, 2).unwrap();
    let mut changed = asset.scene.clone();
    changed.lighting.punctual[0].range = Some(5.);
    assert!(clip.push_with_cameras(&changed, &asset.cameras).is_err());
    assert_eq!(clip.frames(), 0);
    asset.cameras[0].camera = asset.cameras[0].camera.pan(Vec3::X);
    clip.push_with_cameras(&asset.scene, &asset.cameras)
        .unwrap();
    let bytes = clip.glb().unwrap();
    let mut decoded = GltfOptions {
        clip: Some(0),
        ..Default::default()
    }
    .from_slice(&bytes)
    .unwrap();
    decoded.try_pose(0.25).unwrap();
    close(decoded.cameras[0].camera.eye, vec3(0.5, 0., 4.));

    asset.try_pose(1.).unwrap();
    clip.push_with_cameras(&asset.scene, &asset.cameras)
        .unwrap();
    let bytes = clip.glb().unwrap();
    let (mut decoded, clip) = import::gltf_animated(&bytes, 0).unwrap();
    clip.try_pose(&mut decoded, 1.).unwrap();
    close(decoded.lighting.lights[0].direction, Vec3::X);
    close(decoded.lighting.punctual[0].position, Vec3::X * 6.);
    close(
        decoded.lighting.punctual[0].spot.unwrap().direction,
        Vec3::NEG_X,
    );
}

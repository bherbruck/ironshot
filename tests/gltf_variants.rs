#![cfg(feature = "import")]

use ironshot::{
    Camera, Instance, Material, Mesh, Scene, SceneError,
    export::{self, ExportError, MaterialVariant, TransformClip},
    glam::{Affine2, Mat4, Vec2, Vec3},
    import::{GltfCamera, GltfOptions},
    shading::AlphaMode,
    texture::{Texture, TextureMap, TextureSet},
};
use std::sync::Arc;

fn assembly() -> Scene {
    let mesh = Arc::new(
        Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]])
            .unwrap()
            .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::Y])
            .unwrap(),
    );
    let mut scene = Scene::default();
    for i in 0..4 {
        scene.push(
            Instance::new(mesh.clone(), Material::default())
                .with_transform(Mat4::from_translation(Vec3::X * i as f32)),
        );
    }
    scene
}

fn printed() -> Arc<TextureSet> {
    let map = TextureMap {
        transform: Affine2::from_translation(Vec2::X * 0.125),
        ..TextureMap::new(
            Texture::from_rgba8(2, 1, vec![220, 10, 20, 0, 255, 25, 50, 255]).unwrap(),
        )
    };
    Arc::new(TextureSet {
        base_color: Some(map),
        ..Default::default()
    })
}

fn variants(scene: &Scene) -> [MaterialVariant; 2] {
    let mut a = MaterialVariant::new("Rød");
    let mut b = MaterialVariant::new("Gold");
    let maps = printed();
    let stripe = Material {
        alpha_mode: AlphaMode::Mask { cutoff: 0.7 },
        clearcoat: 0.85,
        ..Material::default()
    };
    // First two parts have identical bindings. Third references the
    // same image with a different material. Fourth always stays plain.
    for part in &scene.instances[..2] {
        a.insert(part.id, stripe, Some(maps.clone()));
        b.insert(part.id, stripe, Some(maps.clone()));
    }
    a.insert(
        scene.instances[2].id,
        Material {
            alpha_mode: AlphaMode::Blend,
            ..stripe
        },
        Some(maps),
    );
    let mut gold = scene.instances[2].clone();
    gold.material = Material::srgb([254, 182, 42]);
    b.capture(&gold);
    [a, b]
}

#[test]
fn extension_shares_pixels_accessors_and_identical_bindings() {
    let scene = assembly();
    let variants = variants(&scene);
    let bytes = export::glb_with_variants(&scene, Some(&[]), &variants).unwrap();
    let glb = gltf::Gltf::from_slice(&bytes).unwrap();
    assert_eq!(glb.meshes().len(), 3);
    assert_eq!(glb.images().len(), 1);
    assert_eq!(glb.textures().len(), 1);
    assert_eq!(glb.materials().len(), 4);
    let mut meshes = glb.meshes();
    let first = meshes.next().unwrap().primitives().next().unwrap();
    let mut mappings = first.mappings();
    assert_eq!(mappings.next().unwrap().variants(), &[0, 1]);
    assert!(mappings.next().is_none());
    let third = meshes.next().unwrap().primitives().next().unwrap();
    assert_eq!(
        first.get(&gltf::Semantic::Positions).unwrap().index(),
        third.get(&gltf::Semantic::Positions).unwrap().index()
    );
    assert_eq!(third.mappings().count(), 2);
    assert_eq!(
        meshes
            .next()
            .unwrap()
            .primitives()
            .next()
            .unwrap()
            .mappings()
            .count(),
        0
    );
    for extension in [
        "KHR_materials_variants",
        "KHR_materials_clearcoat",
        "KHR_texture_transform",
        "KHR_lights_punctual",
    ] {
        assert!(
            glb.extensions_used().any(|name| name == extension),
            "{extension}"
        );
    }
    assert!(
        glb.extensions_required()
            .all(|name| name != "KHR_materials_variants")
    );
    assert_eq!(
        bytes,
        export::glb_with_variants(&scene, Some(&[]), &variants).unwrap()
    );
    assert_eq!(
        export::glb(&scene).unwrap(),
        export::glb_with_variants(&scene, None, &[]).unwrap()
    );
}

#[test]
fn export_import_all_and_reexport_keep_defaults_and_selectable_surfaces() {
    let scene = assembly();
    let original = export::glb_with_variants(&scene, None, &variants(&scene)).unwrap();
    let options = GltfOptions::default();
    let (model, alternatives) = options.from_slice_variants(&original).unwrap();
    assert_eq!(model.variants, ["Rød", "Gold"]);
    assert_eq!(alternatives[0].name, "Rød");
    assert!(
        model
            .scene
            .instances
            .iter()
            .all(|part| part.textures.is_none())
    );
    let copy = export::glb_with_variants(&model.scene, None, &alternatives).unwrap();
    for (index, variant) in alternatives.iter().enumerate() {
        let selected = options.from_slice_variant(&copy, index).unwrap();
        let mut applied = model.scene.clone();
        variant.apply(&mut applied).unwrap();
        for (a, b) in applied.instances.iter().zip(&selected.scene.instances) {
            assert_eq!(a.material, b.material);
            let pixels = |p: &Instance| {
                p.textures
                    .as_ref()
                    .map(|set| set.base_color.as_ref().unwrap().texture.rgba().to_vec())
            };
            assert_eq!(pixels(a), pixels(b));
        }
        let parts = &selected.scene.instances;
        assert!(Arc::ptr_eq(&parts[0].mesh, &parts[3].mesh));
        assert!(Arc::ptr_eq(
            parts[0].textures.as_ref().unwrap(),
            parts[1].textures.as_ref().unwrap()
        ));
        assert_eq!(
            parts[0].material.alpha_mode,
            AlphaMode::Mask { cutoff: 0.7 }
        );
        assert_eq!(parts[0].coverage(0, Vec3::X), 0.);
        assert_eq!(parts[0].coverage(0, Vec3::new(0.5, 0.5, 0.)), 1.);
        assert_eq!(parts[3].material, model.scene.instances[3].material);
        assert!(parts[3].textures.is_none());
        if index == 0 {
            assert_eq!(parts[2].material.alpha_mode, AlphaMode::Blend);
        } else {
            assert_eq!(
                parts[2].material.albedo,
                Material::srgb([254, 182, 42]).albedo
            );
            assert!(parts[2].textures.is_none());
        }
    }
}

#[test]
fn variants_share_rigid_animation_cameras_and_lights() {
    let mut scene = assembly();
    let mut cameras = [GltfCamera {
        name: Some("Trim".into()),
        aspect_ratio: Some(1.5),
        camera: Camera::default(),
    }];
    let mut clip = TransformClip::new_with_cameras(&scene, &cameras, 2).unwrap();
    let finishes = variants(&scene);
    scene.instances[0].transform = Mat4::from_translation(Vec3::Z);
    cameras[0].camera.eye += Vec3::X;
    cameras[0].camera.target += Vec3::X;
    clip.push_with_cameras(&scene, &cameras).unwrap();
    let bytes = clip.glb_with_variants(&finishes).unwrap();
    let options = GltfOptions {
        scene: None,
        clip: Some(0),
    };
    let (mut model, finishes) = options.from_slice_variants(&bytes).unwrap();
    let mut selected = options.from_slice_variant(&bytes, 1).unwrap();
    finishes[1].apply(&mut model.scene).unwrap();
    for time in [0.5, 0.0, 0.25] {
        model.try_pose(time).unwrap();
        selected.try_pose(time).unwrap();
        assert!(
            model.cameras[0]
                .camera
                .eye
                .abs_diff_eq(Camera::default().eye + Vec3::X * (time * 2.), 1e-5)
        );
        assert_eq!(model.cameras[0].camera.eye, selected.cameras[0].camera.eye);
        assert!(model.has_lighting);
        let part = &selected.scene.instances[0];
        assert!(
            part.transform
                .w_axis
                .truncate()
                .abs_diff_eq(Vec3::Z * (time * 2.), 1e-5)
        );
        assert_eq!(part.transform, model.scene.instances[0].transform);
        assert_eq!(part.material, model.scene.instances[0].material);
        assert_eq!(part.material.alpha_mode, AlphaMode::Mask { cutoff: 0.7 });
        assert_eq!(
            selected.scene.instances[2].material.albedo,
            Material::srgb([254, 182, 42]).albedo
        );
    }
}

#[test]
fn invalid_overrides_fail_before_application_or_encoding() {
    let mut scene = assembly();
    let default = scene.instances[0].material;
    let mut bad = MaterialVariant::new("invalid");
    bad.insert(scene.instances[0].id, Material::srgb([10, 20, 30]), None);
    bad.insert(999, default, None);
    assert!(matches!(
        bad.apply(&mut scene),
        Err(ExportError::VariantPart(999))
    ));
    assert_eq!(scene.instances[0].material, default);
    assert!(matches!(
        export::glb_with_variants(&scene, None, &[bad]),
        Err(ExportError::VariantPart(999))
    ));
    let mut bad = MaterialVariant::new("invalid");
    let part = &mut scene.instances[0];
    let id = part.id;
    part.mesh =
        Arc::new(Mesh::new(part.mesh.positions().to_vec(), part.mesh.indices().to_vec()).unwrap());
    bad.insert(id, default, Some(printed()));
    assert!(matches!(
        bad.apply(&mut scene),
        Err(ExportError::Scene(SceneError::Textures(_)))
    ));
    bad.insert(
        id,
        Material {
            roughness: f32::NAN,
            ..default
        },
        None,
    );
    assert!(matches!(
        export::glb_with_variants(&scene, None, &[bad]),
        Err(ExportError::Scene(SceneError::Material(_)))
    ));
}

#[cfg(feature = "cli")]
#[test]
fn cli_bake_keeps_finish_choices_and_camera_tracks() {
    let mut scene = assembly();
    let mut cameras = [GltfCamera {
        name: Some("Detail".into()),
        aspect_ratio: Some(1.5),
        camera: Camera::default(),
    }];
    let eye = cameras[0].camera.eye;
    let mut animation = TransformClip::new_with_cameras(&scene, &cameras, 2).unwrap();
    scene.instances[0].transform = Mat4::from_translation(Vec3::Z);
    cameras[0].camera.eye += Vec3::X;
    cameras[0].camera.target += Vec3::X;
    animation.push_with_cameras(&scene, &cameras).unwrap();
    let file = tempfile::tempdir().unwrap();
    std::fs::write(
        file.path().join("input.glb"),
        animation.glb_with_variants(&variants(&scene)).unwrap(),
    )
    .unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(file.path())
        .args([
            "input.glb",
            "--clip",
            "0",
            "--frames",
            "6",
            "--fps",
            "12",
            "--bake-motion",
            "--keep-variants",
            "-o",
            "baked.glb",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut model = GltfOptions {
        scene: None,
        clip: Some(0),
    }
    .load_variant(file.path().join("baked.glb"), 1)
    .unwrap();
    assert_eq!(model.variants, ["Rød", "Gold"]);
    assert_eq!(model.cameras.len(), 1);
    model.try_pose(0.25).unwrap();
    assert!(
        model.cameras[0]
            .camera
            .eye
            .abs_diff_eq(eye + Vec3::X * 0.5, 1e-5)
    );
    assert!(
        model.scene.instances[0]
            .transform
            .w_axis
            .truncate()
            .abs_diff_eq(Vec3::Z * 0.5, 1e-5)
    );
}

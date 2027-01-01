#![cfg(feature = "import")]

use ironshot::{
    Camera, Frame, Instance, Material, PathTracer, Projection, Scene, SceneError, export, geometry,
    glam::{Affine2, Mat4, Vec2, Vec3},
    import::{self, GltfOptions, ImportError},
    texture::{Filter, Texture, TextureMap, TextureSet, Wrap},
};
use serde_json::{Value, json};

fn stripes() -> TextureMap {
    // Green controls relative thickness. Red, blue and alpha deliberately differ.
    TextureMap {
        filter: Filter::Nearest,
        wrap_u: Wrap::Clamp,
        ..TextureMap::new(
            Texture::from_rgba8(3, 1, vec![255, 0, 255, 255, 0, 128, 255, 0, 0, 255, 0, 0])
                .unwrap(),
        )
    }
}

fn slab(factor: f32) -> Scene {
    let mesh = geometry::cuboid(Vec3::new(4., 4., 2.)).unwrap();
    let uv = mesh
        .positions()
        .iter()
        .map(|p| {
            // The two faces have opposing texture orientations. The attenuation
            // must come from the entry face for the entire segment.
            Vec2::new(0.5 + p.z.signum() * p.x / 4., 0.5)
        })
        .collect();
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ONE;
    let material = Material {
        base_ior: 1.,
        roughness: 0.,
        transmission: 1.,
        absorption: Vec3::new(2f32.ln(), 4f32.ln(), 0.),
        ..Default::default()
    };
    scene.push(
        Instance::new(mesh.with_uvs(uv).unwrap(), material)
            .with_textures(TextureSet::default().with_thickness_texture(stripes(), factor)),
    );
    scene
}

fn trace(scene: &Scene, x: f32, z: f32) -> Vec3 {
    let mut frame = Frame::new(1, 1).unwrap();
    frame.enable_linear();
    let camera = Camera {
        eye: Vec3::new(x, 0., z),
        target: Vec3::new(x, 0., if z == 0. { -1. } else { 0. }),
        projection: Projection::Orthographic { height: 0.001 },
        ..Default::default()
    };
    PathTracer {
        samples: 1,
        bounces: 2,
        seed: 42,
    }
    .render(scene, &camera, &mut frame);
    frame.linear().unwrap()[0]
}

fn edit(bytes: &[u8], update: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut glb = gltf::binary::Glb::from_slice(bytes).unwrap();
    let mut doc: Value = serde_json::from_slice(&glb.json).unwrap();
    update(&mut doc);
    glb.json = serde_json::to_vec(&doc).unwrap().into();
    glb.to_vec().unwrap()
}

fn volume(bytes: &[u8]) -> Value {
    let glb = gltf::binary::Glb::from_slice(bytes).unwrap();
    let doc: Value = serde_json::from_slice(&glb.json).unwrap();
    doc["materials"][0]["extensions"]["KHR_materials_volume"].clone()
}

#[test]
fn cpu_tracer_uses_entry_green_once_and_measures_travel_in_world_units() {
    let mut scene = slab(7.25);
    scene.instances[0].transform = Mat4::from_scale(Vec3::new(1., 1., 0.75));
    let glb = export::glb_with_cameras(&scene, &[]).unwrap();
    let doc = gltf::Gltf::from_slice(&glb).unwrap();
    assert_eq!(doc.images().len(), 1);
    let material = doc.materials().next().unwrap();
    assert!(
        material
            .transmission()
            .unwrap()
            .transmission_texture()
            .is_none()
    );
    let optical = material.volume().unwrap();
    assert_eq!(optical.thickness_factor(), 7.25);
    assert!(optical.thickness_texture().is_some());
    let required = edit(&glb, |doc| {
        doc["extensionsRequired"] = json!(["KHR_materials_volume", "KHR_materials_transmission"]);
    });
    let imported = import::gltf_scene(&required).unwrap();
    let reimported =
        import::gltf_scene(&export::glb_with_cameras(&imported, &[]).unwrap()).unwrap();
    for asset in [&scene, &imported, &reimported] {
        let maps = asset.instances[0].textures.as_ref().unwrap();
        assert!(maps.transmission_texture().is_none());
        assert_eq!(maps.thickness_texture().unwrap().filter, Filter::Nearest);
        assert_eq!(maps.thickness_factor(), Some(7.25));
        assert_eq!(
            maps.sample_thickness(Vec2::splat(0.5)),
            Some(7.25 * (128. / 255.))
        );
        for (x, z, path_length, g) in [
            (-1.4, 3., 1.5, 0.),
            (0., 3., 1.5, 128. / 255.),
            (1.4, 3., 1.5, 1.),
            (1.4, -3., 1.5, 0.),
            (-1.4, -3., 1.5, 1.),
            (-1.4, 0., 0.75, 1.),
            (1.4, 0., 0.75, 0.),
        ] {
            let expected = scene.instances[0].material.transmittance(path_length * g);
            let actual = trace(asset, x, z);
            assert!(
                actual.abs_diff_eq(expected, 1e-5),
                "{x} {z}: {actual:?} vs {expected:?}"
            );
        }
    }
}

#[test]
fn glb_retains_authored_volume_even_when_attenuation_is_inactive() {
    let input = export::glb_with_cameras(&slab(1.), &[]).unwrap();
    for (factor, distance) in [(0., Some(5.5)), (2.75, None), (1.5, Some(3.25))] {
        let doc = edit(&input, |doc| {
            let v = &mut doc["materials"][0]["extensions"]["KHR_materials_volume"];
            v["thicknessFactor"] = json!(factor);
            v["attenuationColor"] = json!([0., 0.45, 1.]);
            v.as_object_mut().unwrap().remove("attenuationDistance");
            if let Some(d) = distance {
                v["attenuationDistance"] = json!(d);
            }
        });
        let mut scene = import::gltf_scene(&doc).unwrap();
        let after = volume(&export::glb(&scene).unwrap());
        let before = volume(&doc);
        assert_eq!(after["thicknessFactor"], before["thicknessFactor"]);
        assert_eq!(after["attenuationDistance"], before["attenuationDistance"]);
        let color =
            |v: &Value| serde_json::from_value::<[f32; 3]>(v["attenuationColor"].clone()).unwrap();
        assert_eq!(color(&after), color(&before));
        assert!(after["thicknessTexture"].is_object());
        if factor == 0. || distance.is_none() {
            assert_eq!(scene.instances[0].material.absorption, Vec3::ZERO);
            assert!(trace(&scene, 1.4, 3.).abs_diff_eq(Vec3::ONE, 1e-6));
        } else {
            let changed = Vec3::new(0.4, 0.2, 0.1);
            scene.instances[0].material.absorption = changed;
            let copy = import::gltf_scene(&export::glb(&scene).unwrap()).unwrap();
            assert!(
                copy.instances[0]
                    .material
                    .absorption
                    .abs_diff_eq(changed, 1e-6)
            );
        }
    }
}

#[test]
fn transmission_and_thickness_can_share_image_bytes_with_independent_samplers() {
    let mut scene = slab(2.);
    let mut through = stripes();
    through.transform = Affine2::from_translation(Vec2::X * -0.25);
    let mut volume_map = through.clone();
    volume_map.transform = Affine2::from_scale_angle_translation(Vec2::new(-1., 1.), 0., Vec2::X);
    volume_map.wrap_u = Wrap::Mirror;
    let maps = TextureSet {
        transmission: Some(through),
        ..Default::default()
    }
    .with_thickness_texture(volume_map, 2.);
    scene.instances[0].textures = Some(maps.into());
    let bytes = export::glb(&scene).unwrap();
    let glb = gltf::Gltf::from_slice(&bytes).unwrap();
    assert_eq!(glb.images().len(), 1);
    assert_eq!(glb.textures().len(), 2);
    let restored = import::gltf_scene(&bytes).unwrap();
    let maps = restored.instances[0].textures.as_ref().unwrap();
    let red = maps.transmission_texture().unwrap();
    let green = maps.thickness_texture().unwrap();
    assert!(std::ptr::eq(red.texture.rgba(), green.texture.rgba()));
    assert_eq!(green.wrap_u, Wrap::Mirror);
    for uv in [
        Vec2::new(0.1, 0.5),
        Vec2::new(0.5, 0.5),
        Vec2::new(0.9, 0.5),
    ] {
        let original = scene.instances[0].textures.as_ref().unwrap();
        assert_eq!(maps.sample_thickness(uv), original.sample_thickness(uv));
        assert_eq!(
            red.sample_data(uv),
            original.transmission_texture().unwrap().sample_data(uv)
        );
    }
}

#[test]
fn invalid_thickness_parameters_and_accessors_fail_cleanly() {
    for f in [f32::NAN, -0.25, f32::INFINITY] {
        assert!(matches!(slab(f).validate(), Err(SceneError::Textures(_))));
    }
    let mut invalid = stripes();
    invalid.transform.translation.x = f32::NAN;
    let mut scene = slab(1.);
    scene.instances[0].textures = Some(
        TextureSet::default()
            .with_thickness_texture(invalid, 1.)
            .into(),
    );
    assert!(matches!(scene.validate(), Err(SceneError::Textures(_))));
    let bytes = export::glb(&slab(2.)).unwrap();
    let bad = edit(&bytes, |doc| {
        doc["materials"][0]["extensions"]["KHR_materials_volume"]["thicknessTexture"]["index"] =
            json!(99);
    });
    assert!(import::gltf_scene(&bad).is_err());
    let missing = edit(&bytes, |doc| {
        doc["materials"][0]["extensions"]["KHR_materials_volume"]["thicknessTexture"]["texCoord"] =
            json!(3);
    });
    assert!(matches!(
        GltfOptions::default().from_slice(&missing),
        Err(ImportError::MissingUv(3))
    ));
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[test]
#[ignore = "requires a GPU"]
fn gpu_thickness_uses_entry_uv_and_restores_outer_medium() {
    use ironshot::{Renderer, gpu::trace::GpuPathTracer};

    let mut tracer = GpuPathTracer::headless(4, 5).unwrap();
    let mut frame = Frame::new(5, 5).unwrap();
    frame.enable_linear();
    let mut check = |scene: &Scene, x: f32, z: f32, expected: Vec3| {
        let camera = Camera {
            eye: Vec3::new(x, 0., z),
            target: Vec3::new(x, 0., z - 1.),
            projection: Projection::Orthographic { height: 0.01 },
            ..Default::default()
        };
        tracer.render_frame(scene, &camera, &mut frame).unwrap();
        for &rgb in frame.linear().unwrap() {
            assert!(
                rgb.z > 0. && (rgb / rgb.z).abs_diff_eq(expected, 0.001),
                "x {x}, z {z}: {rgb} vs {expected}"
            );
        }
    };
    let mut scene =
        import::gltf_scene(&export::glb_with_cameras(&slab(7.25), &[]).unwrap()).unwrap();
    let outer = scene.instances[0].material;
    let middle = 128. / 255.;
    check(&scene, -1.4, 3., Vec3::ONE);
    check(&scene, 0., 3., outer.transmittance(2. * middle));
    check(&scene, 1.4, 3., outer.transmittance(2.));
    // Camera inside. Use the back face's opposing UV at the first exit.
    check(&scene, -1.4, 0., outer.transmittance(1.));
    check(&scene, 1.4, 0., Vec3::ONE);
    check(&slab(0.), 1.4, 3., Vec3::ONE);
    // Shared texels. Shift only red to the fully transmitting first texel,
    // leaving green at the opposite end of the image.
    let mut packed = scene.clone();
    let green = stripes();
    let mut red = green.clone();
    red.transform = Affine2::from_translation(-2. * Vec2::X);
    let maps = TextureSet {
        transmission: Some(red),
        ..Default::default()
    }
    .with_thickness_texture(green, 4.);
    packed.instances[0].textures = Some(maps.into());
    check(&packed, 1.4, 3., outer.transmittance(2.));
    // Two half-unit outer legs around a one-unit inner shell.
    let inner = Material {
        absorption: Vec3::Y * 2f32.ln(),
        ..outer
    };
    scene.push(Instance::new(geometry::cuboid(Vec3::ONE).unwrap(), inner));
    check(
        &scene,
        0.,
        3.,
        outer.transmittance(middle) * inner.transmittance(1.),
    );
}

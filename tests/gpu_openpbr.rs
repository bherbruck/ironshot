#![cfg(all(feature = "gpu", not(target_arch = "wasm32")))]

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, Mesh, Projection, Renderer, Scene,
    glam::{Vec2, Vec3, vec3},
    gpu::trace::GpuPathTracer,
    shading::{AreaLight, Hdri},
    texture::{Texture, TextureMap, TextureSet},
    trace::{
        OpenPbr, OpenPbrError, ThinFilm,
        passes::{LightGroups, LightPass, LightSource},
    },
};
use std::f32::consts::TAU;

fn panel(origin: Vec3, u: Vec3, v: Vec3) -> Mesh {
    let uv = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
    let corners = uv.map(|p| origin + u * (p.x - 0.5) + v * (p.y - 0.5));
    Mesh::new(corners.to_vec(), vec![[0, 1, 2], [0, 2, 3]])
        .unwrap()
        .with_uvs(uv.to_vec())
        .unwrap()
}

fn stage(view: Vec3) -> (Scene, Camera, OpenPbr) {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    scene.lighting.background = Vec3::ZERO;
    let base = Material {
        albedo: vec3(0.65, 0.42, 0.17),
        roughness: 0.61,
        metallic: 0.28,
        tangent: vec3(0.8, 0.6, 0.),
        anisotropy: 0.51,
        clearcoat: 0.68,
        coat_roughness: 0.48,
        coat_ior: 1.42,
        ..Default::default()
    };
    let finish = OpenPbr {
        base_diffuse_roughness: 0.73,
        specular_color: vec3(0.47, 0.86, 0.98),
        coat_color: vec3(1., 0.86, 0.78),
        coat_anisotropy: -0.33,
        fuzz_color: vec3(0.19, 0.68, 0.97),
        fuzz_weight: 0.62,
        fuzz_roughness: 0.68,
        thin_film: ThinFilm {
            weight: 0.94,
            thickness_nm: 528.,
            ior: 2.17,
            variation_nm: 3.,
        },
        ..Default::default()
    };
    scene.push(Instance::new(panel(Vec3::ZERO, Vec3::X, Vec3::Y), base));
    let camera = Camera {
        eye: view,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.0001 },
        ..Default::default()
    };
    (scene, camera, finish)
}

fn near(got: Vec3, expected: Vec3, tol: f32) {
    assert!(
        got.abs_diff_eq(expected, tol),
        "{got:?} vs {expected:?}, tolerance {tol}"
    );
}

#[test]
#[ignore = "requires a GPU"]
fn layered_finish_matches_cpu_directional_light_splits_and_textured_normals() {
    let view = vec3(0.52, -0.24, 0.7).normalize();
    let (mut scene, camera, finish) = stage(view);
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(-0.32, 0.45, 0.82), vec3(1.7, 0.8, 0.5)),
        DirectionalLight::new(vec3(0.78, 0.42, 0.16), vec3(0.35, 0.8, 1.4)),
    ];
    let mut groups = LightGroups::default();
    groups.assign("Key", LightSource::Directional(0)).unwrap();
    groups.assign("Rim", LightSource::Directional(1)).unwrap();
    let mut gpu = GpuPathTracer::headless(2, 0).unwrap();
    let mut frame = Frame::new(2, 2).unwrap();
    assert_eq!(
        gpu.set_openpbr(&scene, 1, finish),
        Err(OpenPbrError::Instance)
    );
    gpu.set_openpbr(&scene, 0, finish).unwrap();
    let data = |rgba: [u8; 4]| TextureMap::new(Texture::from_rgba8(1, 1, rgba.into()).unwrap());
    for maps in [
        None,
        Some(TextureSet {
            base_color: Some(data([198, 227, 158, 255])),
            metallic_roughness: Some(data([0, 145, 219, 255])),
            normal: Some(data([143, 105, 247, 255])),
            normal_scale: 0.7,
            ..Default::default()
        }),
    ] {
        scene.instances[0].textures = maps.map(Into::into);
        let (m, n) = scene.instances[0].surface(0, Vec3::X, Vec3::Z);
        let kernel = finish.bsdf(&m, n, view).unwrap();
        let passes = gpu
            .render_lighting(&scene, &camera, &mut frame, Some(&groups))
            .unwrap();
        let mut diffuse = Vec3::ZERO;
        let mut glossy = Vec3::ZERO;
        for (i, light) in scene.lighting.lights.iter().enumerate() {
            let e = kernel.evaluate(light.direction);
            diffuse += e.diffuse * light.radiance;
            glossy += e.glossy * light.radiance;
            near(
                passes.group_pixel(0)[i + 1],
                e.value() * light.radiance,
                0.0015,
            );
        }
        let pixel = passes.pixels()[0];
        near(pixel[LightPass::DiffuseDirect], diffuse, 0.0015);
        near(pixel[LightPass::GlossyDirect], glossy, 0.0015);
        near(pixel.beauty(), frame.linear().unwrap()[0], 1e-5);
        assert_eq!(frame.ids()[0], scene.instances[0].id);
    }
    gpu.set_openpbr(&scene, 0, finish).unwrap();
    assert_eq!(gpu.accumulated_samples(), 2);
    gpu.clear_openpbr();
    assert_eq!(gpu.accumulated_samples(), 0);
    scene.instances[0].material.transmission = 0.5;
    assert_eq!(
        gpu.set_openpbr(&scene, 0, finish),
        Err(OpenPbrError::Surface)
    );
}

#[test]
#[ignore = "requires a GPU, requests experimental ray queries"]
fn f82_tint_matches_metal_reflection_at_the_reference_angle() {
    let view = vec3(48_f32.sqrt() / 7., 0., 1. / 7.);
    let (mut scene, camera, _) = stage(view);
    scene.instances[0].material = Material {
        roughness: 0.52,
        metallic: 1.,
        albedo: vec3(0.9, 0.65, 0.14),
        ..Default::default()
    };
    let l = vec3(-view.x, 0., view.z);
    scene.lighting.lights = vec![DirectionalLight::new(l, Vec3::ONE)];
    let mut gpu = GpuPathTracer::headless_with_ray_query(4, 0).unwrap();
    let mut frame = Frame::new(2, 2).unwrap();
    frame.enable_linear();
    let tint = vec3(0.42, 0.71, 0.96);
    let mut reference = Vec3::ZERO;
    for color in [Vec3::ONE, tint] {
        let finish = OpenPbr {
            specular_color: color,
            ..Default::default()
        };
        gpu.set_openpbr(&scene, 0, finish).unwrap();
        assert_eq!(gpu.accumulated_samples(), 0);
        gpu.render_progressive(&scene, &camera, &mut frame).unwrap();
        let pixel = frame.linear().unwrap()[0];
        if color == Vec3::ONE {
            reference = pixel;
        } else {
            near(pixel / reference, tint, 0.002);
        }
    }
}

#[test]
#[ignore = "requires a GPU"]
fn importance_sampled_dome_cards_and_mesh_emitters_match_quadrature() {
    let view = vec3(0.53, 0.21, 0.75).normalize();
    let (mut scene, camera, finish) = stage(view);
    let kernel = finish
        .bsdf(&scene.instances[0].material, Vec3::Z, view)
        .unwrap();
    let sky = vec3(1., 0.6, 0.2);
    scene.lighting.hdri = Some(Hdri::new(4, 2, vec![sky; 8]).unwrap().into());
    let card = AreaLight::new(
        vec3(-0.6, -0.2, 1.),
        0.8 * Vec3::X,
        -0.65 * Vec3::Y,
        vec3(2., 1.5, 1.),
    );
    let mut hemisphere = Vec3::ZERO;
    let mut rectangle = Vec3::ZERO;
    const N: usize = 160;
    for i in 0..N {
        for j in 0..N {
            let uv = (Vec2::new(i as f32, j as f32) + 0.5) / N as f32;
            let z = uv.x;
            let xy = Vec2::from_angle(TAU * uv.y) * (1. - z * z).sqrt();
            hemisphere += kernel.evaluate(xy.extend(z)).value() * sky * TAU;
            let (dir, _, rgb, pdf) = card.sample(Vec3::ZERO, uv).unwrap();
            rectangle += kernel.evaluate(dir).value() * rgb / pdf;
        }
    }
    hemisphere /= (N * N) as f32;
    rectangle /= (N * N) as f32;
    let mut gpu = GpuPathTracer::headless(256, 1).unwrap();
    gpu.set_openpbr(&scene, 0, finish).unwrap();
    let mut frame = Frame::new(9, 7).unwrap();
    for mesh in [false, true] {
        let mut groups = LightGroups::default();
        groups.assign("Sky", LightSource::Environment).unwrap();
        if mesh {
            // Isolate the light's emission from reflected environment light.
            scene.lighting.areas.clear();
            scene.lighting.hdri = None;
            let lamp = Material {
                albedo: Vec3::ZERO,
                base_ior: 1.,
                emission: card.radiance,
                ..Default::default()
            };
            let id = scene.push(Instance::new(panel(card.center, card.u, card.v), lamp));
            gpu.set_openpbr(
                &scene,
                1,
                OpenPbr {
                    specular_weight: 0.,
                    ..Default::default()
                },
            )
            .unwrap();
            groups.assign("Panel", LightSource::Mesh(id)).unwrap();
        } else {
            scene.lighting.areas.push(card);
            groups.assign("Panel", LightSource::Area(0)).unwrap();
        }
        let passes = gpu
            .render_lighting(&scene, &camera, &mut frame, Some(&groups))
            .unwrap();
        let mut mean = [Vec3::ZERO; 2];
        for (i, pixel) in passes.pixels().iter().enumerate() {
            let groups = passes.group_pixel(i);
            near(pixel.beauty(), frame.linear().unwrap()[i], 1e-5);
            near(pixel.beauty(), groups[1] + groups[2], 1e-5);
            for k in 0..2 {
                mean[k] += groups[k + 1];
            }
        }
        let n = passes.pixels().len() as f32;
        near(
            mean[0] / n,
            if mesh { Vec3::ZERO } else { hemisphere },
            0.012,
        );
        near(mean[1] / n, rectangle, 0.012);
    }
}

#[test]
#[ignore = "requires a GPU"]
fn secondary_wall_preserves_first_surface_lobe_split() {
    let (mut scene, camera, finish) = stage(Vec3::Z);
    // The camera and the first hit are below a diffuse ceiling. A beam
    // from below illuminates the ceiling alone. No direct light reaches
    // the front of the coated panel.
    scene.lighting.lights = vec![DirectionalLight::new(vec3(0.5, 0., -1.), Vec3::ONE)];
    scene.push(Instance::new(
        panel(Vec3::Z * 2., Vec3::X * 50., -Vec3::Y * 50.),
        Material {
            albedo: Vec3::splat(0.8),
            ..Default::default()
        },
    ));
    let mut gpu = GpuPathTracer::headless(128, 1).unwrap();
    gpu.set_openpbr(&scene, 0, finish).unwrap();
    gpu.set_openpbr(
        &scene,
        1,
        OpenPbr {
            specular_weight: 0.,
            ..Default::default()
        },
    )
    .unwrap();
    let mut frame = Frame::new(4, 4).unwrap();
    let mut groups = LightGroups::default();
    groups
        .assign("Bounce", LightSource::Directional(0))
        .unwrap();
    let layers = gpu
        .render_lighting(&scene, &camera, &mut frame, Some(&groups))
        .unwrap();
    for (i, pixel) in layers.pixels().iter().enumerate() {
        let diffuse = pixel[LightPass::DiffuseIndirect];
        let glossy = pixel[LightPass::GlossyIndirect];
        assert!(diffuse.min_element() > 0. && glossy.min_element() > 0.);
        near(diffuse + glossy, pixel.beauty(), 1e-5);
        near(layers.group_pixel(i)[1], pixel.beauty(), 1e-5);
    }
    scene.instances.pop();
    assert!(gpu.render_frame(&scene, &camera, &mut frame).is_err());
    gpu.clear_openpbr();
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
}

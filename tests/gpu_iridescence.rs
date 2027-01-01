#![cfg(all(feature = "gpu", not(target_arch = "wasm32")))]

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, Mesh, Projection, Renderer, Scene,
    geometry,
    glam::{Affine2, Vec2, Vec3, vec3},
    gpu::trace::GpuPathTracer,
    shading::Iridescence,
    texture::{Filter, Texture, TextureMap, TextureSet},
    trace::{
        ThinFilm,
        passes::{LightGroups, LightPass, LightSource},
    },
};

fn stage(view: Vec3) -> (Scene, Camera) {
    let mut scene = Scene::default();
    scene.lighting.lights.clear();
    scene.lighting.ambient = Vec3::ZERO;
    let camera = Camera {
        eye: view,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 0.001 },
        ..Default::default()
    };
    (scene, camera)
}

fn panel(z: f32, material: Material) -> Instance {
    let uvs = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
    let positions = uvs.map(|uv| ((uv - Vec2::splat(0.5)) * 4.).extend(z));
    let mesh = Mesh::new(positions.to_vec(), vec![[0, 1, 2], [0, 2, 3]])
        .unwrap()
        .with_uvs(uvs.to_vec())
        .unwrap();
    Instance::new(mesh, material)
}

fn near(got: Vec3, expected: Vec3, tolerance: f32) {
    assert!(
        got.abs_diff_eq(expected, tolerance),
        "{got} vs {expected}, tolerance {tolerance}"
    );
}

fn coating() -> Iridescence {
    Iridescence {
        factor: 0.95,
        ior: 2.1,
        minimum_nm: 80.,
        maximum_nm: 325.,
    }
}

fn reflection(m: Material, cosine: f32) -> Vec3 {
    let film = m.iridescence.unwrap();
    ThinFilm {
        weight: film.factor,
        thickness_nm: film.maximum_nm,
        variation_nm: 0.,
        ior: film.ior,
    }
    .reflectance(cosine, m.base_ior, m.roughness)
}

#[test]
#[ignore = "requires a GPU"]
fn opaque_dielectric_metal_and_mapped_mixture_match_cpu_and_reconstruct() {
    let view = vec3(0.6, 0., 0.8);
    let (mut scene, camera) = stage(view);
    let light = DirectionalLight::new(vec3(-0.72, 0.07, 0.69), vec3(1.2, 0.85, 1.));
    scene.lighting.lights.push(light);
    let base = Material {
        albedo: vec3(0.88, 0.45, 0.12),
        roughness: 0.55,
        clearcoat: 0.42,
        coat_roughness: 0.47,
        anisotropy: -0.28,
        iridescence: Some(coating()),
        ..Default::default()
    };
    scene.push(panel(0., base));
    let mut gpu = GpuPathTracer::headless(2, 0).unwrap();
    let mut frame = Frame::new(2, 2).unwrap();
    // One image with two deliberately different transforms. The red
    // strength comes from the left texel, green thickness from the right.
    let image = Texture::from_rgba8(2, 1, vec![183, 0, 0, 255, 0, 119, 0, 255]).unwrap();
    let map = |dx| TextureMap {
        transform: Affine2::from_translation(Vec2::new(dx, 0.)),
        filter: Filter::Nearest,
        ..TextureMap::new(image.clone())
    };
    for metallic in [0., 1., 0.54] {
        let part = &mut scene.instances[0];
        part.material.metallic = metallic;
        if metallic == 0.54 {
            part.material.iridescence = Some(Iridescence {
                minimum_nm: 615.,
                maximum_nm: 0.,
                ..coating()
            });
            part.textures = Some(
                TextureSet::default()
                    .with_iridescence_textures(Some(map(-0.25)), Some(map(0.25)))
                    .into(),
            );
        }
        let (m, n) = part.surface(0, vec3(0.5, 0., 0.5), Vec3::Z);
        let irradiance = light.radiance * light.direction.z;
        let expected = m.brdf(n, view, light.direction) * irradiance;
        let passes = gpu
            .render_lighting(&scene, &camera, &mut frame, None)
            .unwrap();
        let pixel = passes.pixels()[0];
        near(pixel.beauty(), expected, 0.001);
        near(frame.linear().unwrap()[0], expected, 0.001);
        let sum = pixel[LightPass::GlossyDirect] + pixel[LightPass::DiffuseDirect];
        near(sum, expected, 0.001);
        if metallic == 1. {
            near(pixel[LightPass::DiffuseDirect], Vec3::ZERO, 1e-5);
        } else {
            assert!(pixel[LightPass::DiffuseDirect].min_element() > 0.);
        }
    }
}

#[test]
#[ignore = "requires a GPU"]
fn glass_splits_rgb_between_reflected_environment_and_embedded_emitter() {
    let (mut scene, camera) = stage(Vec3::Z);
    let ambient = vec3(0.8, 0.9, 1.);
    scene.lighting.ambient = ambient;
    let glass = Material {
        roughness: 0.,
        iridescence: Some(coating()),
        absorption: vec3(0.4, 1., 0.8),
        ..Material::glass()
    };
    let mut pane = panel(0., glass);
    let map = |pixel: [u8; 4]| TextureMap::new(Texture::from_rgba8(1, 1, pixel.into()).unwrap());
    let maps = TextureSet {
        transmission: Some(map([255, 0, 0, 255])),
        ..Default::default()
    }
    .with_thickness_texture(map([0, 96, 0, 255]), 1.)
    .with_iridescence_textures(Some(map([231, 0, 0, 255])), Some(map([0, 162, 0, 255])));
    pane.textures = Some(maps.into());
    let (m, _) = pane.surface(0, Vec3::X, Vec3::Z);
    scene.push(pane);
    let emission = vec3(2., 1.4, 0.9);
    let id = scene.push(panel(
        -1.,
        Material {
            emission,
            ..Default::default()
        },
    ));
    let mut groups = LightGroups::default();
    groups.assign("Sky", LightSource::Environment).unwrap();
    groups.assign("Lamp", LightSource::Mesh(id)).unwrap();
    let mut gpu = GpuPathTracer::headless(2, 0).unwrap();
    let mut frame = Frame::new(2, 2).unwrap();
    let passes = gpu
        .render_lighting(&scene, &camera, &mut frame, Some(&groups))
        .unwrap();
    let f = reflection(m, 1.);
    let reflected = f * ambient;
    let transmitted = emission * (Vec3::ONE - f) * m.transmittance(1.) / m.base_ior.powi(2);
    near(passes.group_pixel(0)[1], reflected, 0.0002);
    near(passes.group_pixel(0)[2], transmitted, 0.0002);
    let pixel = passes.pixels()[0];
    near(pixel[LightPass::GlossyDirect], reflected, 0.0002);
    near(pixel[LightPass::TransmissionDirect], transmitted, 0.0002);
    near(pixel.beauty(), reflected + transmitted, 0.0002);
}

#[test]
#[ignore = "requires a GPU"]
fn rough_glass_matches_projected_ggx_at_oblique_incidence_and_resets() {
    let view = vec3(0.8, 0., 0.6);
    let (mut scene, camera) = stage(view);
    let light = DirectionalLight::new(vec3(-view.x, 0., view.z), Vec3::ONE);
    scene.lighting.lights.push(light);
    let mut glass = Material {
        roughness: 0.56,
        iridescence: Some(coating()),
        ..Material::glass()
    };
    scene.push(panel(0., glass));
    let mut gpu = GpuPathTracer::headless(2, 0).unwrap();
    let mut frame = Frame::new(2, 2).unwrap();
    frame.enable_linear();
    for nm in [325., 170., 0.] {
        glass.iridescence.as_mut().unwrap().maximum_nm = nm;
        scene.instances[0].material = glass;
        gpu.render_progressive(&scene, &camera, &mut frame).unwrap();
        assert_eq!(gpu.accumulated_samples(), 2);
        // For the mirror direction the microfacet normal equals +Z.
        let mu = view.z;
        let alpha = glass.alpha();
        let smith = 2. * mu / (mu + (mu * mu + alpha * alpha * (1. - mu * mu)).sqrt());
        let kernel = glass.specular_pdf(Vec3::Z, view, light.direction) * smith;
        near(
            frame.linear().unwrap()[0],
            reflection(glass, mu) * kernel,
            0.0007,
        );
    }
}

#[test]
#[ignore = "requires a GPU, requests experimental ray queries"]
fn reciprocal_slab_and_internal_reflection_preserve_rgb_branch_weights() {
    let (mut scene, mut camera) = stage(Vec3::Z * 2.);
    scene.lighting.ambient = Vec3::ONE;
    let glass = Material {
        roughness: 0.,
        iridescence: Some(coating()),
        ..Material::glass()
    };
    scene.push(Instance::new(geometry::cuboid(Vec3::ONE).unwrap(), glass));
    let mut gpu = GpuPathTracer::headless_with_ray_query(128, 1).unwrap();
    let mut frame = Frame::new(8, 8).unwrap();
    frame.enable_linear();
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    // At two interfaces the only paths reaching the sky are R and TT.
    // On the second interface each channel shares the sampled outcome.
    let f = reflection(glass, 1.);
    let expected = f + (Vec3::ONE - f).powf(2.);
    let mean = frame.linear().unwrap().iter().copied().sum::<Vec3>() / 64.;
    near(mean, expected, 0.009);
    // Every face from the interior diagonal is beyond the critical angle.
    camera.eye = Vec3::ZERO;
    camera.target = vec3(0.93, 1., 1.09);
    gpu.render_frame(&scene, &camera, &mut frame).unwrap();
    assert!(frame.linear().unwrap().iter().all(|&v| v == Vec3::ZERO));
}

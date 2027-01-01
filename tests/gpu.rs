#![cfg(feature = "gpu")]

use std::sync::Arc;

use ironshot::{
    Camera, Frame, Instance, Material, Mesh, Rasterizer, Renderer, Scene,
    glam::{Mat4, Vec3, vec3},
    gpu::GpuRenderer,
};

fn panels() -> Scene {
    let quad = Mesh::new(
        vec![
            vec3(-0.6, -0.6, 0.0),
            vec3(0.6, -0.6, 0.0),
            vec3(0.6, 0.6, 0.0),
            vec3(-0.6, 0.6, 0.0),
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    )
    .unwrap();
    // Exercise exact integer transport beyond a float's 24 bits of precision.
    let flat = Arc::new(
        quad.clone()
            .with_faces(vec![0xface_0001, 0xface_0002])
            .unwrap(),
    );
    let smooth = quad
        .with_normals(vec![
            vec3(-0.4, -0.3, 1.0),
            vec3(0.4, -0.3, 1.0),
            vec3(0.4, 0.3, 1.0),
            vec3(-0.4, 0.3, 1.0),
        ])
        .unwrap();
    let mut scene = Scene::default();
    scene.push(
        Instance::new(flat.clone(), Material::srgb([190, 76, 36]))
            .with_transform(Mat4::from_translation(vec3(-1.6, 0.3, 0.0))),
    );
    // Leave this panel unlabelled to test the fallback to triangle indices.
    scene.push(
        Instance::new(smooth, Material::srgb([30, 161, 204]))
            .with_transform(Mat4::from_rotation_y(0.32) * Mat4::from_scale(vec3(0.9, 1.3, 1.0))),
    );
    let luminous = Material {
        emission: vec3(0.05, 0.3, 2.5),
        ..Material::default()
    };
    scene.push(
        Instance::new(flat, luminous)
            .with_transform(Mat4::from_translation(vec3(1.6, -0.35, 0.35))),
    );
    scene
}

fn compare_pixel(cpu: &Frame, gpu: &Frame, x: u32, y: u32) {
    let i = (y * cpu.width() + x) as usize;
    let key = |frame: &Frame| frame.pick(x, y).map(|p| (p.id, p.face));
    assert_eq!(key(cpu), key(gpu), "pick at ({x}, {y})");
    if cpu.ids()[i] == 0 {
        assert_eq!(gpu.depth()[i], f32::INFINITY);
    } else {
        let delta = (cpu.depth()[i] - gpu.depth()[i]).abs();
        assert!(delta < 5e-5, "depth error {delta} at ({x}, {y})");
    }
    let offset = i * 4;
    let a = &cpu.rgba()[offset..offset + 4];
    let b = &gpu.rgba()[offset..offset + 4];
    assert!(
        a.iter().zip(b).all(|(&a, &b)| a.abs_diff(b) <= 2),
        "sRGB at ({x}, {y}): CPU {a:?}, GPU {b:?}"
    );
    if let Some(linear) = cpu.linear() {
        let a = linear[i];
        let b = gpu.linear().unwrap()[i];
        assert!(
            a.abs_diff_eq(b, 0.004),
            "linear at ({x}, {y}): CPU {a}, GPU {b}"
        );
    }
}

fn compare_frame(renderer: &mut GpuRenderer, scene: &Scene, camera: Camera, gpu: &mut Frame) {
    let mut cpu = gpu.clone();
    Rasterizer::default().render(scene, &camera, &mut cpu);
    renderer.render_frame(scene, &camera, gpu).unwrap();
    assert_eq!(cpu.linear().is_some(), gpu.linear().is_some());
    let (width, height) = (gpu.width(), gpu.height());
    for (x, y) in [(0, 0), (width - 1, height - 1), (1, height / 2)] {
        compare_pixel(&cpu, gpu, x, y);
    }
    // Probe both triangles away from silhouettes and the shared diagonal.
    // The renderer and CPU may quantize a boundary to different subpixels.
    let rays = camera.rays(gpu.aspect());
    for instance in &scene.instances {
        for &(x, y) in &[(-0.35, 0.1), (-0.15, 0.35), (0.35, -0.1), (0.15, -0.35)] {
            let world = instance.transform.transform_point3(vec3(x, y, 0.0));
            let uv = rays.project(world).unwrap().uv;
            let x = (uv.x * width as f32) as u32;
            let y = (uv.y * height as f32) as u32;
            assert_eq!(cpu.pick(x, y).unwrap().id, instance.id);
            compare_pixel(&cpu, gpu, x, y);
        }
    }
}

#[test]
#[ignore = "requires a GPU"]
fn headless_matches_cpu_across_resizes_and_mesh_changes() {
    let mut renderer = GpuRenderer::headless().unwrap();
    let mut scene = panels();
    let camera = Camera {
        eye: Vec3::Z * 5.5,
        near: 0.5,
        far: 20.0,
        ..Camera::default()
    };
    // Neither row byte count is a multiple of the GPU copy alignment.
    let mut frame = Frame::new(181, 95).unwrap();
    compare_frame(&mut renderer, &scene, camera, &mut frame);
    assert_eq!(renderer.cached_meshes(), 2);

    frame.enable_linear();
    scene.instances.reverse();
    scene.instances[2].transform = Mat4::from_translation(vec3(-1.5, -0.6, 0.0));
    scene.instances[2].material = Material::srgb([82, 164, 60]);
    compare_frame(&mut renderer, &scene, camera, &mut frame);
    assert!(frame.linear().unwrap().iter().any(|rgb| rgb.z > 2.0));
    assert_eq!(renderer.cached_meshes(), 2);

    let mut resized = Frame::new(137, 89).unwrap();
    compare_frame(&mut renderer, &scene, camera.orthographic(), &mut resized);
    assert_eq!(renderer.cached_meshes(), 2);
    scene.instances.remove(1);
    compare_frame(&mut renderer, &scene, camera.orthographic(), &mut resized);
    assert_eq!(renderer.cached_meshes(), 1);
    assert!(resized.pick(68, 44).is_none());

    scene.instances.clear();
    compare_frame(&mut renderer, &scene, camera, &mut frame);
    assert_eq!(renderer.cached_meshes(), 0);
    assert!(frame.ids().iter().all(|&id| id == 0));
}

#[test]
#[ignore = "requires a GPU"]
fn host_can_record_two_distinct_poses_before_submission() {
    use ironshot::gpu::{COLOR, wgpu};
    use ironshot::{
        glam::Vec2,
        texture::{Texture, TextureMap, TextureSet},
    };
    let host = GpuRenderer::headless().unwrap();
    let device = host.device();
    let queue = host.queue();
    let mut embedded = GpuRenderer::from_device(device.clone(), queue.clone()).unwrap();
    let mut commands = device.create_command_encoder(&Default::default());
    let target = |format| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("external image"),
            format,
            dimension: wgpu::TextureDimension::D2,
            size: wgpu::Extent3d {
                width: 65,
                height: 65,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    };
    let camera = Camera {
        eye: Vec3::Z * 4.,
        ..Default::default()
    };
    let mut scene = panels();
    let invalid = target(wgpu::TextureFormat::Rgba8Unorm);
    assert!(
        embedded
            .encode(&mut commands, &scene, &camera, &invalid)
            .is_err()
    );
    let poses = [target(COLOR), target(COLOR)];
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("two pixel probes"),
        size: 512,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let panel = &mut scene.instances[1];
    panel.mesh = Arc::new((*panel.mesh).clone().with_uvs(vec![Vec2::ZERO; 4]).unwrap());
    for (index, image) in poses.iter().enumerate() {
        // A new material and atlas for each pass. The first draw must still
        // see its red map after the renderer replaces it with green.
        scene.instances[1].material.emission = Vec3::splat(10. + index as f32);
        let texel = if index == 0 {
            vec![255, 0, 0, 255]
        } else {
            vec![0, 255, 0, 255]
        };
        scene.instances[1].textures = Some(Arc::new(TextureSet {
            emission: Some(TextureMap::new(Texture::from_rgba8(1, 1, texel).unwrap())),
            ..Default::default()
        }));
        embedded
            .encode(&mut commands, &scene, &camera, image)
            .unwrap();
        let mut source = image.as_image_copy();
        source.origin = wgpu::Origin3d { x: 32, y: 32, z: 0 };
        commands.copy_texture_to_buffer(
            source,
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: index as u64 * 256,
                    bytes_per_row: Some(256),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }
    assert_eq!(
        embedded.picking_texture().unwrap().format(),
        wgpu::TextureFormat::Rg32Uint
    );
    queue.submit([commands.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |result| result.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let pixels = buffer.get_mapped_range(..).unwrap();
    assert!(pixels[0] > pixels[1] && pixels[257] > pixels[256]);
}

#[test]
#[ignore = "requires a GPU"]
fn preview_iridescence_matches_cpu_for_uniform_and_textured_films() {
    use ironshot::glam::{Affine2, Vec2};
    use ironshot::shading::{AlphaMode, Iridescence, Studio};
    use ironshot::texture::{Texture, TextureMap, TextureSet};

    let mut renderer = GpuRenderer::headless().unwrap();
    let camera = Camera {
        eye: Vec3::Z * 5.5,
        near: 0.5,
        far: 20.,
        ..Camera::default()
    };
    let mut scene = panels();
    scene.lighting.studio = Some(Studio {
        intensity: 0.25,
        rotation: 0.2,
    });
    for light in &mut scene.lighting.lights {
        light.radiance *= 0.4;
    }
    for (inst, metallic) in scene.instances.iter_mut().zip([0., 0.5, 1.]) {
        inst.material = Material {
            metallic,
            roughness: 0.48,
            albedo: vec3(0.6, 0.35, 0.1),
            transmission: 0.7,
            iridescence: Some(Iridescence {
                factor: 1.,
                ior: 1.95,
                minimum_nm: 490.,
                maximum_nm: 250.,
            }),
            ..Material::default()
        };
    }
    let mut frame = Frame::new(377, 211).unwrap();
    frame.enable_linear();
    compare_frame(&mut renderer, &scene, camera, &mut frame);
    let uniform = frame.linear().unwrap().to_vec();

    // Share one image between differently transformed scalar channels.
    let red =
        TextureMap::new(Texture::from_rgba8(2, 1, vec![255, 170, 0, 255, 0, 48, 0, 255]).unwrap());
    let mut green = red.clone();
    green.transform = Affine2::from_translation(Vec2::new(0.35, 0.));
    let maps = Arc::new(TextureSet::default().with_iridescence_textures(Some(red), Some(green)));
    for inst in &mut scene.instances {
        inst.mesh = Arc::new(
            (*inst.mesh)
                .clone()
                .with_uvs(vec![Vec2::Y, Vec2::ONE, Vec2::X, Vec2::ZERO])
                .unwrap(),
        );
        inst.textures = Some(maps.clone());
        inst.material.iridescence.as_mut().unwrap().maximum_nm = 0.;
    }
    compare_frame(&mut renderer, &scene, camera, &mut frame);
    assert!(
        uniform
            .iter()
            .zip(frame.linear().unwrap())
            .any(|(a, b)| !a.abs_diff_eq(*b, 0.01))
    );

    // Changing the factor on one material must leave the other films intact.
    scene.instances[0]
        .material
        .iridescence
        .as_mut()
        .unwrap()
        .factor = 0.;
    scene.instances[1].material.alpha_mode = AlphaMode::Blend;
    scene.instances[1].material.opacity = 0.65;
    compare_frame(&mut renderer, &scene, camera, &mut frame);
}

#[test]
#[ignore = "requires a GPU"]
fn preview_samples_shared_maps_and_invalidates_edited_materials() {
    use ironshot::glam::{Affine2, Vec2, Vec4};
    use ironshot::texture::{Filter, Texture, TextureMap, TextureSet, Wrap};
    let mut renderer = GpuRenderer::headless().unwrap();
    eprintln!("adapter: {:?}", renderer.adapter_name());
    let mut scene = panels();
    let camera = Camera {
        eye: Vec3::Z * 5.5,
        near: 0.5,
        far: 20.0,
        ..Camera::default()
    };
    let uv = vec![Vec2::Y, Vec2::ONE, Vec2::X, Vec2::ZERO];
    let flat = Arc::new(
        (*scene.instances[0].mesh)
            .clone()
            .with_uvs(uv.clone())
            .unwrap(),
    );
    let smooth = Arc::new(
        (*scene.instances[1].mesh)
            .clone()
            .with_uvs(uv)
            .unwrap()
            .with_tangents(vec![Vec4::new(0., 1., 0., -1.); 4])
            .unwrap(),
    );
    let mut tiled = TextureMap::new(
        Texture::from_rgba8(
            2,
            2,
            vec![
                255, 120, 50, 255, 12, 242, 89, 255, 197, 130, 208, 255, 79, 147, 241, 255,
            ],
        )
        .unwrap(),
    );
    tiled.transform =
        Affine2::from_scale_angle_translation(Vec2::new(1.6, 1.9), 0.25, Vec2::new(-0.6, -0.2));
    tiled.wrap_v = Wrap::Mirror;
    let mut scalar = tiled.clone();
    scalar.filter = Filter::Nearest;
    scalar.wrap_u = Wrap::Clamp;
    scalar.transform = Affine2::from_translation(Vec2::new(-0.3, 0.2));
    let maps = Arc::new(TextureSet {
        base_color: Some(tiled.clone()),
        metallic_roughness: Some(scalar.clone()),
        emission: Some(tiled),
        transmission: Some(scalar),
        normal: Some(TextureMap::new(
            Texture::from_rgba8(1, 1, vec![185, 91, 220, 255]).unwrap(),
        )),
        normal_scale: 0.61,
    });
    for (i, instance) in scene.instances.iter_mut().enumerate() {
        instance.mesh = if i == 1 { smooth.clone() } else { flat.clone() };
        instance.textures = Some(maps.clone());
        instance.material.metallic = 0.42;
        instance.material.transmission = 0.6;
    }
    scene.instances[1].transform *= Mat4::from_scale(vec3(-1., 1., 1.));
    let mut frame = Frame::new(377, 211).unwrap();
    frame.enable_linear();
    compare_frame(&mut renderer, &scene, camera, &mut frame);
    scene.instances[1].transform *= Mat4::from_rotation_z(0.25);
    compare_frame(&mut renderer, &scene, camera, &mut frame);
    Arc::make_mut(scene.instances[0].textures.as_mut().unwrap()).base_color = None;
    scene.instances.swap(1, 2); // Adjacent instances of one mesh, different texture sets.
    compare_frame(&mut renderer, &scene, camera, &mut frame);
    scene.instances[1].textures = None;
    compare_frame(&mut renderer, &scene, camera, &mut frame);
    assert_eq!(renderer.cached_meshes(), 2);
}

#![cfg(all(feature = "gpu", not(target_arch = "wasm32")))]

use ironshot::{
    AlphaMode, Camera, Instance, Material, Mesh, Projection, Scene,
    glam::{Mat4, Quat, Vec2, Vec3, Vec4, vec3},
    gpu::{GpuRenderer, mattes},
    texture::{Filter, Texture, TextureMap, TextureSet},
    trace::passes::{Passes, Surface, View},
};
use std::sync::Arc;

const FACE: u32 = u32::MAX - 7;
const SIZE: [u32; 2] = [37, 29];

fn camera() -> Camera {
    Camera {
        eye: Vec3::Z * 3.,
        target: Vec3::ZERO,
        projection: Projection::Orthographic { height: 2.8 },
        ..Default::default()
    }
}

fn panel(shear: f32) -> Mesh {
    let positions = [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)]
        .map(|(x, y)| vec3(x + shear * y, y, 0.))
        .to_vec();
    // The BVH skips a degenerate triangle. Both real triangles have
    // the same CAD label, so only the source ordinal identifies them.
    Mesh::new(positions, vec![[0, 0, 0], [0, 1, 2], [0, 2, 3]])
        .unwrap()
        .with_faces(vec![0, FACE, FACE])
        .unwrap()
        .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y])
        .unwrap()
        .with_normals(vec![
            Vec3::Z,
            vec3(0.08, 0.12, 1.),
            Vec3::Z,
            vec3(-0.1, 0.02, 1.),
        ])
        .unwrap()
}

fn reflected() -> Mat4 {
    Mat4::from_scale_rotation_translation(
        vec3(-1.24, 0.92, 1.),
        Quat::from_rotation_y(0.14),
        vec3(0.067, -0.053, 0.),
    )
}

fn solid(rgba: [u8; 4]) -> TextureMap {
    TextureMap::new(Texture::from_rgba8(1, 1, rgba.to_vec()).unwrap())
}

fn cutout() -> TextureSet {
    let mut map = TextureMap::new(
        Texture::from_rgba8(2, 1, vec![255, 255, 255, 0, 255, 255, 255, 255]).unwrap(),
    );
    map.filter = Filter::Nearest;
    TextureSet {
        base_color: Some(map),
        ..Default::default()
    }
}

fn compare(
    gpu: &GpuRenderer,
    center: View<'_>,
    previous: Option<View<'_>>,
    next: Option<View<'_>>,
) -> Vec<Surface> {
    let reference = Passes::render(SIZE, center, previous, next, &[], 1).unwrap();
    let result = mattes::surfaces(gpu.device(), gpu.queue(), SIZE, center, previous, next).unwrap();
    assert_eq!(result.len(), reference.surfaces().len());
    for (i, (a, b)) in result.iter().zip(reference.surfaces()).enumerate() {
        assert_eq!(
            (a.part, a.face, a.triangle, a.valid),
            (b.part, b.face, b.triangle, b.valid),
            "pixel {i}"
        );
        for (v, w) in [
            (a.barycentric, b.barycentric),
            (a.position, b.position),
            (a.normal, b.normal),
            (a.albedo, b.albedo),
            (a.emission, b.emission),
        ] {
            assert!(v.abs_diff_eq(w, 3e-5), "pixel {i}, {a:?} vs {b:?}");
        }
        assert!(a.uv.abs_diff_eq(b.uv, 3e-5), "pixel {i}");
        assert!(
            a.previous.abs_diff_eq(b.previous, 1e-4),
            "pixel {i}, {a:?} vs {b:?}"
        );
        assert!(
            a.next.abs_diff_eq(b.next, 1e-4),
            "pixel {i}, {a:?} vs {b:?}"
        );
        assert!((a.roughness - b.roughness).abs() < 3e-5);
        assert!((a.metallic - b.metallic).abs() < 3e-5);
        assert!((a.depth - b.depth).abs() < 3e-5);
    }
    result
}

#[test]
#[ignore = "requires a native GPU"]
fn center_ray_keeps_duplicate_labels_original_winding_and_textured_attributes() {
    let gpu = GpuRenderer::headless().unwrap();
    let camera = Camera {
        projection: Projection::Perspective { fov_y: 0.87 },
        lens_radius: 0.1,
        focus_distance: Some(4.),
        ..camera()
    };
    for tangents in [false, true] {
        let mesh = if tangents {
            panel(0.)
                .with_tangents(vec![Vec4::new(1., 0., 0., 1.); 4])
                .unwrap()
        } else {
            panel(0.)
        };
        let mut scene = Scene::default();
        let maps = TextureSet {
            base_color: Some(solid([188, 23, 87, 130])),
            emission: Some(solid([60, 110, 200, 255])),
            metallic_roughness: Some(solid([34, 152, 141, 255])),
            normal: Some(solid([168, 159, 251, 255])),
            normal_scale: 0.75,
            ..Default::default()
        };
        let material = Material {
            albedo: vec3(0.8, 0.4, 0.7),
            metallic: 0.75,
            roughness: 0.7,
            emission: vec3(2., 1.2, 0.9),
            opacity: 0.3,
            alpha_mode: AlphaMode::Blend,
            ..Default::default()
        };
        let panel = Arc::new(mesh);
        let first = scene.push(
            Instance::new(panel.clone(), material)
                .with_textures(maps)
                .with_transform(reflected()),
        );
        let front = scene.push(
            Instance::new(
                panel,
                Material {
                    alpha_mode: AlphaMode::Mask { cutoff: 0.5 },
                    ..Material::default()
                },
            )
            .with_textures(cutout())
            .with_transform(
                Mat4::from_translation(vec3(0.23, 0.18, 0.8)) * Mat4::from_scale(Vec3::splat(0.4)),
            ),
        );
        let data = compare(&gpu, View::new(&scene, &camera), None, None);
        assert!(data.iter().any(|p| p.part == front));
        assert!(data.iter().any(|p| p.part == 0));
        for triangle in [1, 2] {
            assert!(
                data.iter()
                    .any(|p| p.part == first && p.face == FACE && p.triangle == triangle)
            );
        }
    }
}

#[test]
#[ignore = "requires a native GPU"]
fn motion_uses_deformed_vertices_adjacent_alpha_and_unclipped_projections() {
    let gpu = GpuRenderer::headless().unwrap();
    let camera = camera();
    let mut scene = Scene::default();
    let id = scene.push(Instance::new(panel(0.), Material::default()).with_transform(reflected()));
    let mut previous = scene.clone();
    previous.instances[0].mesh = Arc::new(panel(0.22));
    previous.instances[0].textures = Some(Arc::new(cutout()));
    previous.instances[0].material.alpha_mode = AlphaMode::Mask { cutoff: 0.5 };
    // Occlusion in the previous frame does not invalidate correspondence.
    previous.push(
        Instance::new(panel(0.), Material::default())
            .with_transform(Mat4::from_translation(Vec3::Z) * Mat4::from_scale(Vec3::splat(2.))),
    );
    previous.instances.reverse();
    let old_camera = camera.pan(vec3(0.25, -0.4, 0.));
    let mut next = scene.clone();
    next.instances[0].transform = Mat4::from_translation(vec3(2.7, 0.15, 0.));
    let new_camera = Camera {
        projection: Projection::Perspective { fov_y: 0.82 },
        near: 4.,
        ..camera
    };
    let center = View::new(&scene, &camera);
    let data = compare(
        &gpu,
        center,
        Some(View::new(&previous, &old_camera)),
        Some(View::new(&next, &new_camera)),
    );
    let mut hits = data.iter().filter(|p| p.part == id);
    assert!(
        hits.clone()
            .any(|p| p.valid == [true, true] && p.previous.length() > 1.)
    );
    assert!(
        hits.clone()
            .any(|p| p.valid == [false, true] && p.previous == Vec2::ZERO)
    );
    assert!(hits.any(|p| p.uv.x > 0.8 && p.next.length() > SIZE[0] as f32));
    // Topology changes and points behind the eye invalidate only the
    // affected vectors, including with an orthographic camera.
    previous.instances[1].mesh =
        Arc::new(Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]]).unwrap());
    previous.instances[1].textures = None;
    next.instances[0].transform = Mat4::from_translation(Vec3::Z * 4.);
    let data = compare(
        &gpu,
        center,
        Some(View::new(&previous, &camera)),
        Some(View::new(&next, &camera)),
    );
    assert!(data.iter().all(|p| p.valid == [false, false]));
}

#[test]
#[ignore = "requires a native GPU"]
fn center_readback_preserves_pixel_indices_across_batches() {
    let gpu = GpuRenderer::headless().unwrap();
    let camera = camera();
    let mut scene = Scene::default();
    let mesh = Mesh::new(
        vec![
            vec3(-10., -10., 0.),
            vec3(20., -10., 0.),
            vec3(-10., 20., 0.),
        ],
        vec![[0, 1, 2]],
    )
    .unwrap();
    let id = scene.push(Instance::new(mesh, Material::default()));
    let size = [1025, 257];
    let view = View::new(&scene, &camera);
    let data = mattes::surfaces(gpu.device(), gpu.queue(), size, view, None, None).unwrap();
    assert_eq!(data.len(), (size[0] * size[1]) as usize);
    for i in [0, 262143, 262144, data.len() - 1] {
        let p = data[i];
        let x = (i % 1025) as f32 + 0.5;
        let y = (i / 1025) as f32 + 0.5;
        let expected = vec3(x - 512.5, 128.5 - y, 0.) * (2.8 / 257.);
        assert_eq!(p.part, id);
        assert!(p.position.abs_diff_eq(expected, 1e-5), "pixel {i}, {p:?}");
    }
}

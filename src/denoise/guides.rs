use crate::{Camera, Frame, Scene, trace::passes};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use rayon::prelude::*;

/// Return scene-linear albedo and world-space shading normal, in that order,
/// for the first visible surface of each pixel. Both vectors are row-major
/// with the same dimensions and top-left origin as [Frame]. Albedo is in
/// `0..=1`. Normals include texture mapping and face the viewer.
///
/// Use the frame's original scene and camera, before resizing or compositing.
/// CPU and GPU picks are taken at pixel centers, even for a defocused or
/// jittered render. Glass contributes its entry surface, not the refracted
/// scene. A miss, missing pick or unresolvable triangle gives two zero vectors.
/// Volume events and renderer-specific shader overrides are not reconstructed.
///
/// The two output planes cost 24 bytes per pixel. Only meshes with authored
/// CAD face labels need an additional triangle index to resolve shared labels.
/// Invalid scene, camera or frame layout and allocation failures return errors.
pub fn guides(frame: &Frame, scene: &Scene, camera: &Camera) -> Result<(Vec<Vec3>, Vec<Vec3>)> {
    scene.validate()?;
    ensure!(camera.is_valid(), "invalid guide camera");
    let count = frame
        .width
        .checked_mul(frame.height)
        .context("guide dimensions overflow")?;
    ensure!(
        count > 0 && [frame.ids.len(), frame.faces.len(), frame.depth.len()] == [count; 3],
        "guide dimensions do not match the frame's pick buffers"
    );
    let plane = || -> Result<Vec<Vec3>> {
        let mut values = Vec::new();
        values
            .try_reserve_exact(count)
            .context("unable to allocate denoising guides")?;
        values.resize(count, Vec3::ZERO);
        Ok(values)
    };
    let (mut albedo, mut normal) = (plane()?, plane()?);
    let surface = passes::picked_surfaces(frame, scene, camera);
    albedo
        .par_iter_mut()
        .zip(&mut normal)
        .enumerate()
        .for_each(|(i, (a, n))| {
            if let Some((color, direction)) = surface(i)
                && color.is_finite()
                && let Some(unit) = direction.try_normalize()
            {
                *a = color.clamp(Vec3::ZERO, Vec3::ONE);
                *n = unit;
            }
        });
    Ok((albedo, normal))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AlphaMode, Instance, Material, Mesh, PathTracer, Projection, Renderer, geometry,
        texture::{Texture, TextureMap, TextureSet},
        trace::passes::{Passes, View},
    };
    use glam::{Mat4, Vec2, vec3};

    fn camera() -> Camera {
        Camera {
            eye: Vec3::Z * 3.,
            target: Vec3::ZERO,
            ..Camera::default()
        }
    }

    fn textured_panel(renderer: &mut dyn Renderer) {
        let uv = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
        let mesh = Mesh::new(
            uv.map(|p| (2. * p - Vec2::ONE).extend(0.)).to_vec(),
            vec![[0, 1, 2], [0, 2, 3]],
        )
        .unwrap()
        .with_uvs(uv.to_vec())
        .unwrap();
        let map = |rgb: [u8; 4]| TextureMap::new(Texture::from_rgba8(1, 1, rgb.to_vec()).unwrap());
        let texture = TextureSet {
            base_color: Some(map([128, 255, 0, 255])),
            normal: Some(map([255, 128, 255, 255])),
            ..Default::default()
        };
        let transform = Mat4::from_cols(
            Vec3::NEG_Y.extend(0.),
            (-2. * Vec3::X).extend(0.),
            Vec3::Z.extend(0.),
            glam::Vec4::W,
        );
        let mut scene = Scene::default();
        scene.push(
            Instance::new(
                mesh,
                Material {
                    albedo: vec3(1., 0.5, 1.),
                    emission: Vec3::splat(20.),
                    ..Material::default()
                },
            )
            .with_transform(transform)
            .with_textures(texture),
        );
        scene.lighting.exposure = 4.;
        let mut frame = Frame::new(7, 5).unwrap();
        frame.enable_linear();
        let camera = Camera {
            projection: Projection::Orthographic { height: 1. },
            ..camera()
        };
        renderer.render_frame(&scene, &camera, &mut frame).unwrap();
        let (albedo, normal) = guides(&frame, &scene, &camera).unwrap();
        // Mirrored U points down, V points left, and the texture is linear
        // data for normals but sRGB for colors. Neither includes emission.
        let direction = vec3(-1. / 255., -1., 1.).normalize();
        for i in 0..35 {
            assert!(
                albedo[i].abs_diff_eq(vec3(0.2158605, 0.5, 0.), 2e-5),
                "{i}: {:?}",
                albedo[i]
            );
            assert!(
                normal[i].abs_diff_eq(direction, 2e-5),
                "{i}: {:?}",
                normal[i]
            );
        }
    }

    #[test]
    fn linear_color_and_mirrored_tangent_space_from_cpu_picks() {
        textured_panel(&mut PathTracer {
            samples: 1,
            bounces: 0,
            seed: 0,
        });
    }

    #[cfg(feature = "gpu")]
    #[test]
    #[ignore = "requires a GPU"]
    fn linear_color_and_mirrored_tangent_space_from_gpu_picks() {
        textured_panel(&mut crate::gpu::trace::GpuPathTracer::headless(1, 0).unwrap());
    }

    #[test]
    fn repeated_cad_labels_and_translucent_glass_match_the_surface_pass() {
        let mut scene = Scene::default();
        let lens = geometry::sphere(0.75, 24, 12).unwrap();
        let count = lens.indices().len();
        let glass = Material {
            alpha_mode: AlphaMode::Blend,
            opacity: 0.1,
            albedo: vec3(0.9, 0.7, 0.6),
            ..Material::glass()
        };
        scene.push(
            Instance::new(lens.with_faces(vec![u32::MAX; count]).unwrap(), glass)
                .with_transform(Mat4::from_scale(vec3(-1.2, 0.9, 0.8))),
        );
        let camera = camera();
        let mut frame = Frame::new(41, 25).unwrap();
        PathTracer {
            samples: 1,
            bounces: 0,
            seed: 0,
        }
        .render(&scene, &camera, &mut frame);
        let reference =
            Passes::render([41, 25], View::new(&scene, &camera), None, None, &[], 1).unwrap();
        let (a, n) = guides(&frame, &scene, &camera).unwrap();
        assert_eq!((a.len(), n.len()), (1025, 1025));
        assert!(a.contains(&glass.albedo) && a.contains(&Vec3::ZERO));
        for (i, hit) in reference.surfaces().iter().enumerate() {
            assert_eq!(a[i], hit.albedo, "pixel {i}");
            assert!(n[i].abs_diff_eq(hit.normal, 2e-5), "pixel {i}");
        }
    }

    #[test]
    fn invalid_layout_and_unknown_picks_are_safe() {
        let scene = Scene::default();
        let mut frame = Frame::new(2, 1).unwrap();
        frame.ids[0] = 123;
        frame.depth[0] = 0.25;
        let (a, n) = guides(&frame, &scene, &camera()).unwrap();
        assert_eq!(a, [Vec3::ZERO; 2]);
        assert_eq!(n, [Vec3::ZERO; 2]);
        let invalid = Camera {
            near: 0.,
            ..camera()
        };
        assert!(guides(&frame, &scene, &invalid).is_err());
        frame.faces.pop();
        assert!(guides(&frame, &scene, &camera()).is_err());
    }
}

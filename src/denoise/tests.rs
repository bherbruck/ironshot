use super::*;
use crate::{Instance, Material, Projection, geometry};
use glam::Mat4;

// The camera sees one world unit per pixel. Depth 0.5 is the z=0 plane.
fn fixture(w: u32, h: u32) -> (Frame, Scene, Camera) {
    let mut frame = Frame::new(w, h).unwrap();
    frame.enable_linear();
    frame.rgba.fill(255);
    frame.ids.fill(1);
    frame.depth.fill(0.5);
    let mut scene = Scene::default();
    let part = Instance::new(geometry::cuboid(Vec3::ONE).unwrap(), Material::default());
    scene.push(part.clone());
    scene.push(part);
    let camera = Camera {
        eye: Vec3::Z * 5.,
        target: Vec3::ZERO,
        near: 1.,
        far: 9.,
        projection: Projection::Orthographic { height: h as f32 },
        ..Camera::default()
    };
    (frame, scene, camera)
}

#[test]
fn spatial_reduces_noise_preserving_hdr_and_surface_boundaries() {
    let (mut frame, scene, camera) = fixture(24, 16);
    let mut noise = 0.;
    for i in 0..frame.ids.len() {
        let x = i % frame.width;
        let y = i / frame.width;
        let error = if (x + y) % 2 == 0 { 0.25 } else { -0.25 };
        if x >= 16 {
            frame.ids[i] = 2;
            frame.linear[i] = Vec3::splat(1.75);
        } else if x >= 8 {
            frame.depth[i] = 0.85;
            frame.linear[i] = Vec3::splat(2.);
        } else {
            frame.linear[i] = Vec3::splat(2.5 + error);
            noise += error * error;
        }
        frame.faces[i] = i as u32;
    }
    let original = frame.clone();
    Denoiser::default()
        .spatial(&mut frame, &scene, &camera)
        .unwrap();
    assert_eq!(frame.ids, original.ids);
    assert_eq!(frame.depth, original.depth);
    assert_eq!(frame.faces, original.faces);
    let mut residual = 0.;
    for (i, &value) in frame.linear.iter().enumerate() {
        let x = i % frame.width;
        if x >= 8 {
            assert!(value.abs_diff_eq(original.linear[i], 1e-5));
        } else {
            residual += (value.x - 2.5).powi(2);
        }
        assert!(value.min_element() > 1.);
        assert_eq!(frame.rgba[4 * i..4 * i + 4], scene.lighting.rgba(value));
    }
    assert!(residual < 0.25 * noise);
}

// Deterministic, approximately uniform noise in [-1, 1].
fn fluctuation(i: usize) -> f32 {
    let h = (i as u32 + 12345).wrapping_mul(0x9e37_79b9);
    let h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    (h ^ (h >> 15)) as f32 / 2147483648. - 1.
}

#[test]
fn unannotated_and_low_budget_frames_keep_the_broad_filter() {
    let (mut raw, mut scene, camera) = fixture(16, 8);
    scene.instances[0].material = Material::glass();
    for (i, color) in raw.linear.iter_mut().enumerate() {
        *color = Vec3::splat(0.1 + 0.08 * fluctuation(i));
    }
    let mut reference = raw.clone();
    let mut filter = Denoiser::default();
    filter.spatial(&mut reference, &scene, &camera).unwrap();
    assert_ne!(reference.linear, raw.linear);
    // Switch budgets on the same allocation to catch stale range estimates.
    for samples in [128, 1, 4, 0] {
        let mut frame = raw.clone();
        filter.set_samples(samples);
        filter.spatial(&mut frame, &scene, &camera).unwrap();
        if samples == 128 {
            assert_ne!(frame.linear, reference.linear);
        } else {
            assert_eq!(frame.linear, reference.linear);
        }
    }
}

#[test]
fn dark_shadow_stays_sharp_on_a_single_noisy_surface() {
    let (mut frame, scene, camera) = fixture(48, 24);
    let shadow = Vec3::new(0.006, 0.010, 0.016);
    let lit = Vec3::new(0.015, 0.022, 0.039);
    let target = |x| if x < 24 { shadow } else { lit };
    let mut noise = 0.;
    for (i, color) in frame.linear.iter_mut().enumerate() {
        let error = Vec3::splat(0.0009 * fluctuation(i));
        noise += error.length_squared();
        *color = target(i % frame.width) + error;
    }
    let mut filter = Denoiser::default();
    filter.set_samples(64);
    filter.spatial(&mut frame, &scene, &camera).unwrap();
    let mut residual = 0.;
    for row in frame.linear.chunks_exact(frame.width) {
        assert!(row[23].abs_diff_eq(shadow, 0.001));
        assert!(row[24].abs_diff_eq(lit, 0.001));
        for (x, color) in row.iter().enumerate() {
            residual += (*color - target(x)).length_squared();
        }
    }
    assert!(residual < noise * 0.2, "{residual} vs {noise}");
}

#[test]
fn high_sample_filter_preserves_one_pixel_highlights_and_reduces_noise() {
    let (mut frame, scene, camera) = fixture(48, 24);
    let target = |i: usize| if i.is_multiple_of(4) { 0.45 } else { 0.36 };
    let mut noise = 0.;
    for (i, color) in frame.linear.iter_mut().enumerate() {
        let error = 0.022 * fluctuation(i);
        noise += error * error;
        *color = Vec3::splat(target(i) + error);
    }
    let mut filter = Denoiser::default();
    filter.set_samples(256);
    filter.temporal(&mut frame, &scene, &camera).unwrap();
    let mut residual = 0.;
    let mut contrast = 0.;
    for (i, color) in frame.linear.iter().enumerate() {
        residual += (color.x - target(i)).powi(2);
        if i.is_multiple_of(4) {
            contrast += color.x - frame.linear[i + 1].x;
        }
    }
    contrast /= (frame.linear.len() / 4) as f32;
    assert!(contrast > 0.08, "{contrast}");
    assert!(residual < noise * 0.55, "{residual} vs {noise}");
}

#[test]
fn static_average_is_linear_and_reset_drops_history() {
    let (mut frame, scene, camera) = fixture(1, 1);
    let mut filter = Denoiser::default();
    for (input, expected) in [(4., 4.), (0., 2.), (5., 3.)] {
        frame.linear[0] = Vec3::splat(input);
        filter.temporal(&mut frame, &scene, &camera).unwrap();
        assert!(frame.linear[0].abs_diff_eq(Vec3::splat(expected), 1e-6));
    }
    filter.reset();
    frame.linear[0] = Vec3::ZERO;
    filter.temporal(&mut frame, &scene, &camera).unwrap();
    assert_eq!(frame.linear[0], Vec3::ZERO);
}

#[test]
fn moving_point_and_spot_lights_invalidate_static_surface_history() {
    use crate::shading::{PunctualLight, Spot};

    let (mut frame, mut scene, camera) = fixture(1, 1);
    let mut filter = Denoiser::new(0);
    let mut lamp = PunctualLight::point(Vec3::Z, Vec3::ONE);
    let mut sample = |lamp, radiance| {
        scene.lighting.punctual = vec![lamp];
        frame.linear[0] = Vec3::splat(radiance);
        filter.temporal(&mut frame, &scene, &camera).unwrap();
        frame.linear[0]
    };
    assert_eq!(sample(lamp, 4.), Vec3::splat(4.));
    assert_eq!(sample(lamp, 2.), Vec3::splat(3.));
    lamp.position = 2. * Vec3::Z;
    assert_eq!(sample(lamp, 1.), Vec3::ONE);
    let spot = Spot {
        direction: Vec3::NEG_Z,
        inner: 0.1,
        outer: 0.4,
    };
    lamp.spot = Some(spot);
    assert_eq!(sample(lamp, 2.), Vec3::splat(2.));
    lamp.spot = Some(Spot {
        direction: Vec3::X,
        ..spot
    });
    assert_eq!(sample(lamp, 0.), Vec3::ZERO);
}

#[test]
fn rigid_motion_and_camera_pan_follow_the_same_surface() {
    for pan in [true, false] {
        let (mut frame, mut scene, mut camera) = fixture(5, 1);
        let mut filter = Denoiser::new(0);
        frame.linear[1] = Vec3::splat(4.);
        filter.temporal(&mut frame, &scene, &camera).unwrap();
        if pan {
            camera = camera.pan(-Vec3::X);
        } else {
            scene.instances[0].transform = Mat4::from_translation(Vec3::X);
        }
        frame.linear.fill(Vec3::ZERO);
        frame.linear[3] = Vec3::splat(6.);
        filter.temporal(&mut frame, &scene, &camera).unwrap();
        // The object under x=2 was at x=1. The current neighborhood
        // includes 4 so the previous sample survives clamping unchanged.
        assert!(frame.linear[2].abs_diff_eq(Vec3::splat(2.), 1e-5));
    }
}

#[test]
fn fractional_motion_blends_valid_perspective_taps() {
    let (mut frame, mut scene, mut camera) = fixture(5, 1);
    camera.projection = Projection::Perspective {
        fov_y: 2. * 0.1_f32.atan(),
    };
    let depth = camera
        .view_projection(frame.aspect())
        .project_point3(Vec3::ZERO)
        .z;
    frame.depth.fill(depth);
    let mut filter = Denoiser::new(0);
    frame.linear[1] = Vec3::splat(2.);
    frame.linear[2] = Vec3::splat(4.);
    filter.temporal(&mut frame, &scene, &camera).unwrap();

    scene.instances[0].transform = Mat4::from_translation(Vec3::X * 0.5);
    frame.linear.fill(Vec3::ZERO);
    frame.linear[3] = Vec3::splat(6.);
    filter.temporal(&mut frame, &scene, &camera).unwrap();
    // At z=0 the half-unit shift places the old point halfway between
    // columns 1 and 2. Average their interpolated color with this frame.
    assert!(frame.linear[2].abs_diff_eq(Vec3::splat(1.5), 1e-5));
}

#[test]
fn moving_history_cannot_leave_a_highlight_trail() {
    let (mut frame, mut scene, camera) = fixture(5, 1);
    let mut filter = Denoiser::new(0);
    frame.linear[1] = Vec3::splat(100.);
    filter.temporal(&mut frame, &scene, &camera).unwrap();
    scene.instances[0].transform = Mat4::from_translation(Vec3::X);
    frame.linear.fill(Vec3::ZERO);
    frame.linear[3] = Vec3::splat(2.);
    filter.temporal(&mut frame, &scene, &camera).unwrap();
    assert!(frame.linear[2].abs_diff_eq(Vec3::ONE, 1e-5));
}

#[test]
fn disocclusion_rejects_wrong_instance_face_and_depth() {
    for change in 0..3 {
        let (mut frame, mut scene, camera) = fixture(5, 1);
        let mut filter = Denoiser::new(0);
        frame.linear.fill(Vec3::ONE);
        match change {
            0 => frame.ids[1] = 2,
            1 => frame.faces[1] = 8,
            _ => frame.depth[1] = 0.2,
        }
        filter.temporal(&mut frame, &scene, &camera).unwrap();
        scene.instances[0].transform = Mat4::from_translation(Vec3::X);
        frame.ids.fill(1);
        frame.faces.fill(0);
        frame.depth.fill(0.5);
        frame.linear.fill(Vec3::ZERO);
        frame.linear[3] = Vec3::ONE;
        filter.temporal(&mut frame, &scene, &camera).unwrap();
        assert_eq!(frame.linear[2], Vec3::ZERO);
    }
}

#[test]
fn display_exposure_preserves_linear_history_alpha_and_transparent_background() {
    let (mut frame, mut scene, camera) = fixture(2, 1);
    frame.rgba[3] = 91;
    frame.rgba[7] = 0;
    frame.ids[1] = 0;
    frame.depth[1] = f32::INFINITY;
    frame.linear[0] = Vec3::ONE;
    let mut filter = Denoiser::default();
    filter.temporal(&mut frame, &scene, &camera).unwrap();
    scene.lighting.exposure = 1.;
    frame.linear[0] = Vec3::ZERO;
    filter.temporal(&mut frame, &scene, &camera).unwrap();
    assert_eq!(frame.linear[0], Vec3::splat(0.5));
    assert_eq!(frame.rgba[3], 91);
    assert_eq!(frame.rgba[4..], [0, 0, 0, 0]);
}

#[test]
fn missing_linear_and_invalid_inputs_leave_history_intact() {
    let (mut frame, scene, camera) = fixture(1, 1);
    let mut filter = Denoiser::default();
    frame.linear.fill(Vec3::splat(4.));
    filter.temporal(&mut frame, &scene, &camera).unwrap();
    let mut empty = Frame::new(1, 1).unwrap();
    assert!(matches!(
        filter.temporal(&mut empty, &scene, &camera),
        Err(DenoiseError::MissingLinear)
    ));
    frame.depth[0] = f32::NAN;
    assert!(matches!(
        filter.temporal(&mut frame, &scene, &camera),
        Err(DenoiseError::InvalidPixel(0))
    ));
    frame.depth[0] = 0.5;
    frame.linear[0] = Vec3::ZERO;
    filter.temporal(&mut frame, &scene, &camera).unwrap();
    assert_eq!(frame.linear[0], Vec3::splat(2.));
}

#[test]
fn refractive_noise_is_reduced_without_blending_across_parts() {
    let (mut frame, mut scene, camera) = fixture(24, 16);
    scene.instances[0].material = Material::glass();
    for i in 0..frame.ids.len() {
        let (x, y) = (i % 24, i / 24);
        if x >= 16 {
            frame.ids[i] = 2;
            frame.linear[i] = Vec3::splat(5.);
        } else {
            frame.linear[i] = Vec3::splat(if (x + y) % 2 == 0 { 0.015 } else { 0.185 });
        }
    }
    Denoiser::default()
        .spatial(&mut frame, &scene, &camera)
        .unwrap();
    for (i, c) in frame.linear.iter().enumerate() {
        if i % 24 >= 16 {
            assert!(c.abs_diff_eq(Vec3::splat(5.), 1e-5));
        } else {
            assert!((c.x - 0.1).abs() < 0.045, "{i} {c}");
        }
    }
}

#[test]
fn dilated_passes_preserve_filtered_normal_map_detail() {
    use crate::texture::{Texture, TextureMap, TextureSet};
    let (mut frame, mut scene, camera) = fixture(24, 16);
    let mesh = geometry::cuboid(Vec3::ONE).unwrap();
    let uv = mesh.positions().iter().map(|p| p.truncate()).collect();
    scene.instances[0].mesh = mesh.with_uvs(uv).unwrap().into();
    scene.instances[0].textures = Some(
        TextureSet {
            normal: Some(TextureMap::new(
                Texture::from_rgba8(1, 1, vec![128, 128, 255, 255]).unwrap(),
            )),
            ..Default::default()
        }
        .into(),
    );
    for (i, rgb) in frame.linear.iter_mut().enumerate() {
        *rgb = Vec3::splat(0.5 + 0.1 * (i as f32).sin());
    }
    let mut reference = frame.clone();
    Denoiser::new(1)
        .spatial(&mut reference, &scene, &camera)
        .unwrap();
    Denoiser::default()
        .spatial(&mut frame, &scene, &camera)
        .unwrap();
    assert_eq!(frame.linear, reference.linear);
}

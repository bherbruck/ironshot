//! Lens settings use a ratio of the camera-to-target distance so they work
//! for arbitrary CAD units. Pick the model itself, excluding the studio floor.
use crate::{Camera, Instance};
use glam::Vec2;

pub(super) fn configure(
    camera: &mut Camera,
    aperture: f32,
    focus: f32,
) -> Result<(), &'static str> {
    if !(0.0..=0.12).contains(&aperture) || !(0.1..=2.0).contains(&focus) {
        return Err("Invalid aperture or focus distance");
    }
    let distance = camera.eye.distance(camera.target);
    camera.lens_radius = if camera.is_orthographic() {
        0.0
    } else {
        distance * aperture * 0.5
    };
    camera.focus_distance = Some(distance * focus);
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hit {
    pub part: u32,
    pub focus: f32,
}

pub(super) fn pick(parts: &[Instance], camera: &Camera, aspect: f32, uv: Vec2) -> Option<Hit> {
    if !aspect.is_finite()
        || aspect <= 0.
        || !uv.is_finite()
        || uv.min_element() < 0.
        || uv.max_element() > 1.
    {
        return None;
    }
    let ndc = (uv - Vec2::splat(0.5)) * Vec2::new(2., -2.);
    let (origin, direction) = camera.rays(aspect).ray(ndc);
    let cosine = direction.dot(camera.forward());
    let near = camera.near / cosine;
    let mut closest = camera.far / cosine;
    let mut hit = None;
    // Only one ray is needed per click. Transform it once per part and leave
    // the local direction unnormalized to keep all distances in world units.
    for part in parts.iter().filter(|p| p.visible) {
        let inverse = part.transform.inverse();
        let eye = inverse.transform_point3(origin);
        let dir = inverse.transform_vector3(direction);
        let positions = part.mesh.positions();
        for face in part.mesh.indices() {
            let [a, b, c] = face.map(|i| positions[i as usize]);
            let ab = b - a;
            let ac = c - a;
            let p = dir.cross(ac);
            let inv = ab.dot(p).recip();
            let delta = eye - a;
            let u = delta.dot(p) * inv;
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let q = delta.cross(ab);
            let v = dir.dot(q) * inv;
            let depth = ac.dot(q) * inv;
            if v >= 0. && u + v <= 1. && (near..closest).contains(&depth) {
                closest = depth;
                hit = Some(Hit {
                    part: part.id,
                    focus: depth * cosine / camera.eye.distance(camera.target),
                });
            }
        }
    }
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Material, geometry};
    use glam::{Mat4, Vec3, vec2, vec3};
    #[test]
    fn off_axis_pick_uses_nearest_axial_depth_despite_scale() {
        let mut camera = Camera {
            eye: Vec3::Z * 10.,
            ..Default::default()
        };
        let mesh = geometry::cuboid(Vec3::splat(2.)).unwrap();
        let mut front = Instance::new(mesh, Material::default()).with_transform(
            Mat4::from_translation(Vec3::Z * 2.) * Mat4::from_scale(vec3(2., 1., 0.5)),
        );
        let mut back = front.clone();
        front.id = 7;
        back.id = 9;
        back.transform = Mat4::from_scale(vec3(2., 2., 1.));
        let point = pick(&[back, front], &camera, 1., vec2(0.7, 0.5)).unwrap();
        assert_eq!(point.part, 7);
        assert!((point.focus - 0.75).abs() < 1e-5);
        configure(&mut camera, 0.04, point.focus).unwrap();
        assert!((camera.lens_radius - 0.2).abs() < 1e-6);
        assert!((camera.focus_distance.unwrap() - 7.5).abs() < 1e-5);
    }
    #[test]
    fn reject_empty_background_and_disable_orthographic_blur() {
        let mut camera = Camera::default().orthographic();
        assert_eq!(pick(&[], &camera, 1., Vec2::ZERO), None);
        assert!(configure(&mut camera, 0.01, f32::NAN).is_err());
        configure(&mut camera, 0.05, 1.).unwrap();
        assert_eq!(camera.lens_radius, 0.);
    }
}

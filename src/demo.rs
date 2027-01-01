//! A looping, exploded thrust bearing. All geometry is in memory and Y-up.
//! Build the scene once and call [animate] for any frame, in any order.

use std::{
    f32::consts::{PI, TAU},
    sync::Arc,
};

use glam::{Mat4, Vec3, vec2, vec3};

use crate::{
    Camera, Instance, Material, Mesh, Scene,
    animation::smoother,
    camera::Projection,
    geometry::{self, GeometryError},
    shading::{DirectionalLight, Studio},
};

const BALLS: usize = 14;
const BOLTS: usize = 10;
const PITCH: f32 = 1.35;
const RADIUS: f32 = 0.257;
const CONTACT: f32 = 0.20;

fn metal(albedo: Vec3, metallic: f32, roughness: f32) -> Material {
    Material {
        albedo,
        metallic,
        roughness,
        ..Default::default()
    }
}

fn turn(profile: &[(f32, f32)], segments: u32) -> Result<Mesh, GeometryError> {
    let points: Vec<_> = profile.iter().map(|&(r, y)| vec2(r, y)).collect();
    geometry::lathe_profile(&points, segments, 24.)
}

// The raceway is a circular arc tangent to the ball at the base. A slightly
// larger tool radius leaves running clearance on both sides of the contact.
fn race() -> Result<Mesh, GeometryError> {
    let tool = 0.272;
    let center = CONTACT + tool - RADIUS;
    let limit = crate::math::acos(center / tool);
    let mut profile = vec![
        (0.82, -0.22),
        (1.84, -0.22),
        (1.88, -0.18),
        (1.88, -0.13),
        (1.855, -0.116),
        (1.855, -0.085),
        (1.88, -0.071),
        (1.88, -0.038),
        (1.842, 0.),
        (1.71, 0.),
        (1.702, -0.009),
        (1.69, 0.),
    ];
    for i in 0..=12 {
        let angle = limit * (1. - i as f32 / 6.);
        profile.push((
            PITCH + tool * crate::math::sin(angle),
            center - tool * crate::math::cos(angle),
        ));
    }
    profile.extend([
        (1.01, 0.),
        (1., -0.008),
        (0.99, 0.),
        (0.83, 0.),
        (0.78, -0.05),
        (0.78, -0.18),
        (0.82, -0.22),
    ]);
    turn(&profile, 128)
}

// A sector of the bronze cage. Project its perimeter onto the ball pocket,
// then stitch the concentric contours. Adjacent sectors share an open edge.
fn pocket() -> Result<Mesh, GeometryError> {
    const STEPS: u32 = 12;
    let half = PI / BALLS as f32;
    let mut vertices = Vec::new();
    let mut normals = Vec::new();
    let mut triangles = Vec::new();
    for i in 0..4 * STEPS {
        let side = i / STEPS;
        let t = (i % STEPS) as f32 / STEPS as f32;
        let (radius, theta) = match side {
            0 => (1.70, half * (2. * t - 1.)),
            1 => (1.70 - 0.70 * t, half),
            2 => (1.0, half * (1. - 2. * t)),
            _ => (1.0 + 0.70 * t, -half),
        };
        let outer = vec2(crate::math::cos(theta), crate::math::sin(theta)) * radius;
        let center = vec2(PITCH, 0.);
        let inner = center + (outer - center).normalize() * 0.269;
        for p in [outer, inner] {
            vertices.extend([vec3(p.x, 0.065, p.y), vec3(p.x, -0.065, p.y)]);
            normals.extend([Vec3::Y, Vec3::NEG_Y]);
        }
        // Separate the turned and flat faces at the shoulder to give
        // the cylindrical walls continuous radial shading normals.
        vertices.extend_from_within(vertices.len() - 4..);
        let radial = vec3(outer.x, 0., outer.y).normalize() * if radius > PITCH { 1. } else { -1. };
        let inward = vec3(center.x - inner.x, 0., -inner.y).normalize();
        normals.extend([radial, radial, inward, inward]);
        let a = i * 8;
        let b = (a + 8) % (32 * STEPS);
        let mut quad = |a, b, c, d| triangles.extend([[a, b, c], [c, d, a]]);
        quad(a, a + 2, b + 2, b);
        quad(a + 1, b + 1, b + 3, a + 3);
        quad(a + 6, a + 7, b + 7, b + 6);
        if side == 0 || side == 2 {
            quad(a + 4, b + 4, b + 5, a + 5);
        }
    }
    Ok(Mesh::new(vertices, triangles)?.with_normals(normals)?)
}

// The cap starts as a turned blank with an open bore. Broach its inside
// contour to six straight flats. Five samples per flat preserve round edges.
fn screw() -> Result<Mesh, GeometryError> {
    let blank = turn(
        &[
            (0.07, -0.43),
            (0.07, -0.469),
            (0.12, -0.469),
            (0.135, -0.454),
            (0.135, -0.43),
            (0.07, -0.43),
        ],
        30,
    )?;
    let mut points = blank.positions().to_vec();
    for p in &mut points {
        if p.x.hypot(p.z) < 0.08 {
            let angle = crate::math::atan2(p.z, p.x).rem_euclid(PI / 3.) - PI / 6.;
            let scale = (PI / 6.).cos() / crate::math::cos(angle);
            p.x *= scale;
            p.z *= scale;
        }
    }
    Ok(Mesh::new(points, blank.indices().to_vec())?)
}

/// Build the bearing at its exploded pose. Repeated parts share mesh buffers.
pub fn scene() -> Result<Scene, GeometryError> {
    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.009, 0.015, 0.027);
    scene.lighting.ambient = vec3(0.024, 0.028, 0.034);
    scene.lighting.studio = Some(Studio {
        intensity: 0.23,
        rotation: 0.0,
    });
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(-0.65, 1.3, 0.23), vec3(3.2, 3.05, 2.95)),
        DirectionalLight::new(vec3(0.94, 0.05, -0.35), vec3(1.8, 2.0, 2.75)),
        DirectionalLight::new(vec3(-0.18, 0.48, -1.0), vec3(0.45, 0.56, 0.79)),
        DirectionalLight::new(vec3(0.5, -0.73, 0.9), vec3(1.21, 1.47, 1.78)),
    ];
    let steel = metal(vec3(0.57, 0.65, 0.73), 0.72, 0.29);
    let chrome = metal(vec3(0.81, 0.86, 0.93), 0.87, 0.21);
    let graphite = metal(vec3(0.027, 0.041, 0.058), 0.48, 0.37);
    let bronze = metal(vec3(0.98, 0.155, 0.012), 0.32, 0.24);
    let black = metal(Vec3::splat(0.004), 0.12, 0.68);

    let mut repeat = |mesh: Mesh, material, count| {
        let mesh = Arc::new(mesh);
        for _ in 0..count {
            scene.push(Instance::new(Arc::clone(&mesh), material));
        }
    };
    repeat(race()?, steel, 2);
    repeat(
        turn(
            &[
                (0.87, -0.43),
                (1.79, -0.43),
                (1.85, -0.37),
                (1.85, -0.25),
                (1.82, -0.22),
                (0.87, -0.22),
                (0.83, -0.26),
                (0.83, -0.39),
                (0.87, -0.43),
            ],
            128,
        )?,
        graphite,
        2,
    );
    repeat(
        turn(
            &[
                (1.855, -0.114),
                (1.874, -0.114),
                (1.874, -0.087),
                (1.855, -0.087),
                (1.855, -0.114),
            ],
            128,
        )?,
        bronze,
        2,
    );
    repeat(
        turn(
            &[
                (0.92, -0.43),
                (0.94, -0.445),
                (1.01, -0.445),
                (1.025, -0.43),
                (0.92, -0.43),
            ],
            128,
        )?,
        steel,
        2,
    );
    repeat(pocket()?, bronze, BALLS);
    repeat(geometry::sphere(RADIUS, 32, 20)?, chrome, BALLS);

    // Chamfered cap screws with a recessed hex drive on the top flange.
    repeat(screw()?, steel, BOLTS);
    repeat(
        turn(
            &[(0.0, -0.445), (0.07, -0.445), (0.07, -0.432), (0., -0.432)],
            6,
        )?,
        black,
        BOLTS,
    );

    animate(&mut scene, 0.);
    Ok(scene)
}

/// Set the pose of an unmodified [scene] for a normalized loop phase.
/// At 0 the components are separated. Halfway through they are seated.
pub fn animate(scene: &mut Scene, phase: f32) {
    let t = phase.rem_euclid(1.);
    let travel = (2. * t - 1.).abs();
    let lift = smoother((travel - 0.08) / 0.86);
    let gap = CONTACT + 2.59 * lift;
    let spin = TAU * t;
    let bottom = Mat4::from_translation(Vec3::NEG_Y * gap);
    let top = Mat4::from_translation(Vec3::Y * gap)
        * Mat4::from_rotation_y(spin)
        * Mat4::from_rotation_x(PI);
    // The cage rolls at half the rotor speed. An even number of pockets
    // means a half turn closes the loop exactly in the rendered image.
    let cage =
        (0..BALLS).map(|i| Mat4::from_rotation_y(0.5 * spin + TAU * i as f32 / BALLS as f32));
    let balls = cage
        .clone()
        .map(|pose| pose * Mat4::from_translation(Vec3::X * PITCH));
    let bolts = (0..BOLTS).map(|i| {
        top * Mat4::from_rotation_y(TAU * i as f32 / BOLTS as f32)
            * Mat4::from_translation(Vec3::X * 1.455)
    });
    let races = (0..4).flat_map(|_| [bottom, top]);
    let poses = races
        .chain(cage)
        .chain(balls)
        .chain(bolts.clone())
        .chain(bolts);
    for (part, pose) in scene.instances.iter_mut().zip(poses) {
        part.transform = pose;
    }
}

/// A long-lens view with the assembly axis following the image diagonal.
pub fn camera(aspect: f32) -> Camera {
    let tilt = 0.28_f32;
    let elevation = 0.55_f32;
    let eye = vec3(0., elevation.sin(), elevation.cos());
    let up = vec3(-tilt.cos(), tilt.sin() * eye.z, -tilt.sin() * eye.y);
    let half_height = 2.95_f32.max(4.12 / aspect);
    let target = up * 0.15;
    Camera {
        eye: eye * 14. + target,
        target,
        up,
        near: 0.1,
        far: 30.,
        projection: Projection::Perspective {
            fov_y: 2. * crate::math::atan(half_height / 14.),
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seek_preserves_geometry_and_closes_the_loop() {
        let mut assembly = scene().unwrap();
        let poses = |s: &Scene| s.instances.iter().map(|p| p.transform).collect::<Vec<_>>();
        let start = poses(&assembly);
        assert!(Arc::ptr_eq(
            &assembly.instances[0].mesh,
            &assembly.instances[1].mesh
        ));
        animate(&mut assembly, 0.5);
        assert_ne!(start, poses(&assembly));
        assert_eq!(assembly.instances[0].transform.w_axis.y, -CONTACT);
        animate(&mut assembly, 1.);
        assert_eq!(start, poses(&assembly));
        assert_eq!(assembly.instances.len(), 8 + 2 * BALLS + 2 * BOLTS);
    }

    #[test]
    fn exploded_view_fits_both_landscape_and_portrait() {
        let assembly = scene().unwrap();
        assembly.validate().unwrap();
        for aspect in [16. / 9., 1., 9. / 16.] {
            let vp = camera(aspect).view_projection(aspect);
            for item in &assembly.instances {
                let matrix = vp * item.transform;
                for vertex in item.mesh.positions() {
                    let p = matrix.project_point3(*vertex);
                    assert!(p.x.abs() < 1. && p.y.abs() < 1. && (0.0..1.0).contains(&p.z));
                }
            }
        }
    }
}

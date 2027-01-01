//! A fixed-ring epicyclic transmission. Pitch radii are 1, 1 and 3.
use std::{
    f32::consts::{FRAC_PI_2, PI, TAU},
    sync::Arc,
};

use crate::{
    DirectionalLight, Instance, Material, Mesh, Scene, Studio, geometry,
    glam::{Mat4, Vec2, Vec3, vec2, vec3},
};

const TEETH: usize = 12;
const MODULE: f32 = 2.0 / TEETH as f32;
const PLANETS: usize = 3;
const PARTS: usize = 4;

fn metal(albedo: Vec3, roughness: f32) -> Material {
    Material {
        albedo,
        roughness,
        metallic: 0.85,
        ..Material::default()
    }
}

// Sample one involute flank at the root, pitch circle and tip. The
// internal teeth widen with radius. External teeth narrow instead.
fn flank(radius: f32, internal: bool) -> [(f32, f32); 4] {
    let pressure = 22_f32.to_radians();
    let base = radius * pressure.cos();
    let inv = |a: f32| a.tan() - a;
    let sign = if internal { -1.0 } else { 1.0 };
    let half_width = PI * MODULE * 0.235 / radius;
    let at = |r: f32| {
        let angle = (base / r).min(1.0).acos();
        let offset = half_width + sign * (inv(pressure) - inv(angle));
        (r, offset)
    };
    let root = radius - sign * MODULE * 1.12;
    let tip = radius + sign * MODULE * 0.86;
    [
        at(root),
        at(if internal {
            radius + 0.5 * MODULE
        } else {
            base
        }),
        at(radius),
        at(tip),
    ]
}

// An annular solid with a flat back and chamfered front. Walking up
// the outside then down the bore keeps every face outward-wound.
fn wheel(internal: bool) -> Result<Mesh, String> {
    let count = if internal { 3 * TEETH } else { TEETH };
    let pitch = count as f32 * MODULE * 0.5;
    let side = flank(pitch, internal);
    let mut positions = Vec::with_capacity(count * 64);
    let mut triangles = Vec::with_capacity(count * 128);
    for tooth in 0..count {
        for (r, angle) in side
            .iter()
            .map(|&(r, a)| (r, -a))
            .chain(side.iter().rev().copied())
        {
            let ray = Vec2::from_angle(TAU * tooth as f32 / count as f32 + angle);
            let (outer, inner, shoulder) = if internal {
                (3.65, r, 3.55)
            } else {
                (r, 0.344, 0.724)
            };
            for (radius, z) in [
                (outer, -0.18),
                (outer, 0.14),
                (outer - 0.028, 0.18),
                (shoulder, 0.18),
                (shoulder - 0.034, 0.143),
                (inner + 0.028, 0.143),
                (inner, 0.115),
                (inner, -0.18),
            ] {
                positions.push((ray * radius).extend(z));
            }
        }
    }
    for i in 0..(positions.len() as u32 / 8) {
        let a = i * 8;
        let b = (a + 8) % positions.len() as u32;
        for j in 0..8 {
            let k = (j + 1) % 8;
            triangles.extend([[a + j, b + j, a + k], [a + k, b + j, b + k]]);
        }
    }
    Mesh::new(positions, triangles).map_err(|e| e.to_string())
}

/// Assemble a gear train in its rest pose with a neutral studio.
pub fn scene() -> Result<Scene, String> {
    let mut scene = Scene::default();
    scene.lighting.background = vec3(0.009, 0.016, 0.027);
    scene.lighting.ambient = vec3(0.22, 0.26, 0.32);
    scene.lighting.studio = Some(Studio {
        intensity: 0.65,
        rotation: 0.39,
    });
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(-0.55, 0.8, 1.0), vec3(3.6, 3.1, 2.6)),
        DirectionalLight::new(vec3(0.95, -0.25, 0.5), vec3(1.3, 1.9, 2.4)),
    ];
    let brass = metal(vec3(0.97, 0.41, 0.056), 0.32);
    let steel = metal(vec3(0.53, 0.65, 0.76), 0.36);
    let gunmetal = metal(vec3(0.036, 0.071, 0.125), 0.38);
    let socket = metal(vec3(0.008, 0.012, 0.019), 0.48);
    let gear = Arc::new(wheel(false)?);
    let sleeve = Arc::new(
        geometry::lathe_profile(
            &[
                vec2(0.215, -0.18),
                vec2(0.34, -0.18),
                vec2(0.34, 0.21),
                vec2(0.306, 0.244),
                vec2(0.244, 0.244),
                vec2(0.215, 0.215),
                vec2(0.215, -0.18),
            ],
            16,
            30.,
        )
        .map_err(|e| e.to_string())?,
    );
    let pin = Arc::new(geometry::cylinder(0.211, 0.43, 16).map_err(|e| e.to_string())?);
    let mark = Arc::new(geometry::cylinder(0.086, 0.018, 12).map_err(|e| e.to_string())?);
    for i in 0..=PLANETS {
        let (face, shaft) = if i == 0 {
            (brass, steel)
        } else {
            (steel, brass)
        };
        scene.push(Instance::new(gear.clone(), face));
        scene.push(Instance::new(sleeve.clone(), gunmetal));
        scene.push(Instance::new(pin.clone(), shaft));
        scene.push(Instance::new(mark.clone(), socket));
    }
    scene.push(Instance::new(wheel(true)?, gunmetal));
    // Socket screws in the stationary housing.
    let screw = Arc::new(geometry::cylinder(0.102, 0.034, 12).map_err(|e| e.to_string())?);
    let recess = Arc::new(geometry::cylinder(0.053, 0.008, 6).map_err(|e| e.to_string())?);
    for i in 0..12 {
        let pose = Mat4::from_rotation_z(TAU * i as f32 / 12.);
        for (mesh, m, z) in [(&screw, steel, 0.153), (&recess, socket, 0.171)] {
            let transform = pose
                * Mat4::from_translation(vec3(3.415, 0., z))
                * Mat4::from_rotation_x(FRAC_PI_2);
            scene.push(Instance::new(mesh.clone(), m).with_transform(transform));
        }
    }
    animate(&mut scene, 0.);
    Ok(scene)
}

/// Front-facing camera with enough clearance to fit the entire transmission.
#[must_use]
pub fn camera(aspect: f32) -> crate::Camera {
    let height = 8.8 / aspect.min(1.);
    crate::Camera {
        eye: Vec3::Z * 16.,
        projection: crate::Projection::Perspective {
            fov_y: 2. * (height / 32.).atan(),
        },
        near: 1.,
        far: 64.,
        ..crate::Camera::default()
    }
}

/// Pose a scene returned by [scene] at the given fraction of the motion cycle.
pub fn animate(scene: &mut Scene, phase: f32) {
    // With a stationary ring, Willis' equation gives sun = 4 * carrier.
    // Each planet counter-rotates by three turns relative to the carrier.
    let carrier = TAU * phase.rem_euclid(1.);
    let axis = Mat4::from_rotation_x(FRAC_PI_2);
    for (i, parts) in scene
        .instances
        .as_chunks_mut::<PARTS>()
        .0
        .iter_mut()
        .take(PLANETS + 1)
        .enumerate()
    {
        let pose = if i == 0 {
            Mat4::from_rotation_z(4. * carrier)
        } else {
            let azimuth = carrier + TAU * (i - 1) as f32 / PLANETS as f32;
            let center = (2. * Vec2::from_angle(azimuth)).extend(0.);
            // At zero, each planet presents gaps to both sun and ring teeth.
            Mat4::from_translation(center) * Mat4::from_rotation_z(PI / TEETH as f32 - 2. * carrier)
        };
        parts[0].transform = pose;
        parts[1].transform = pose * axis;
        parts[2].transform = pose * axis;
        parts[3].transform = pose * Mat4::from_translation(vec3(0.551, 0., 0.144)) * axis;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitch_circles_roll_without_sliding_and_loop() {
        let mut s = scene().unwrap();
        let initial: Vec<_> = s.instances.iter().map(|p| p.transform).collect();
        animate(&mut s, 0.137);
        let sun = s.instances[0].transform;
        let planets: Vec<_> = (1..=PLANETS)
            .map(|i| s.instances[i * PARTS].transform)
            .collect();
        // After a tiny rotation, points that touched on the pitch circles
        // must agree to first order. The outer contact stays stationary.
        animate(&mut s, 0.13701);
        let advance = |i: usize, old: Mat4| s.instances[i].transform * old.inverse();
        for (i, planet) in planets.into_iter().enumerate() {
            let inner = planet.transform_point3(Vec3::ZERO) * 0.5;
            let outer = inner * 3.0;
            let travel = advance((i + 1) * PARTS, planet);
            assert!(travel.transform_point3(outer).distance(outer) < 1e-6);
            let contact = advance(0, sun).transform_point3(inner);
            assert!(travel.transform_point3(inner).distance(contact) < 1e-6);
        }
        animate(&mut s, 1.0);
        for (part, start) in s.instances.iter().zip(initial) {
            assert_eq!(part.transform, start);
        }
    }
}

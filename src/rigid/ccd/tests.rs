use super::*;
use crate::{
    geometry,
    rigid::{RigidError, collision},
};
use glam::{Quat, vec3};
use std::time::Duration;

fn fast_world() -> World {
    World {
        gravity: Vec3::ZERO,
        floor: None,
        ticks_per_second: 50,
        ccd: Some(CcdOptions::default()),
        ..Default::default()
    }
}

fn sphere(radius: f32) -> Body {
    Body {
        shape: Shape::Sphere { radius },
        friction: 0.,
        restitution: 1.,
        ..Default::default()
    }
}

fn wall(half: Vec3) -> Body {
    Body {
        shape: Shape::Box { half },
        mass: 0.,
        friction: 0.,
        ..Default::default()
    }
}

#[test]
fn two_moving_spheres_bounce_at_exact_time_and_replay() {
    let mut world = fast_world();
    for side in [-1., 1.] {
        world
            .add_body(Body {
                position: Vec3::X * (2. * side),
                velocity: Vec3::X * (-400. * side),
                ..sphere(0.125)
            })
            .unwrap();
    }
    let mut solver = world.solver().unwrap();
    // A whole tick spans 8 m per sphere. They meet at t=4.6875 ms.
    for ms in [2, 8, 20, 81, 1, 7, 40, 8] {
        let time = Duration::from_millis(ms);
        solver.seek(time).unwrap();
        let a = solver.bodies()[0];
        let b = solver.bodies()[1];
        let t = time.as_secs_f32();
        let x = -0.125 - (t - 0.0046875).abs() * 400.;
        assert!((a.position.x - x).abs() < 0.0001, "{ms} {a:?}");
        assert_eq!(a.velocity.x, if ms < 5 { 400. } else { -400. });
        assert_eq!(a.position, -b.position);
        assert_eq!(a.velocity, -b.velocity);
        let mut direct = world.solver().unwrap();
        direct.seek(time).unwrap();
        assert_eq!(solver.bodies(), direct.bodies());
    }
}

#[test]
fn parallel_sweeps_miss_box_corners_outside_the_rounded_envelope() {
    let mut world = fast_world();
    let slab = wall(vec3(0.01, 0.2, 0.2));
    let mut poly = Posed::new(&world, slab).unwrap().unwrap();
    poly.update(slab, 0);
    let v = DVec3::X * 200.;
    let r = 0.1;
    // Both traces intersect the expanded AABB. Only the second reaches
    // the spherical corner, at an independent point-sphere root.
    assert!(sphere_poly(vec3(-1., 0.28, 0.28), r, v, &poly).is_none());
    let t = sphere_poly(vec3(-1., 0.26, 0.26), r, v, &poly).unwrap();
    let expected = (0.99 - (0.01f64 - 2. * 0.06 * 0.06).sqrt()) / 200.;
    assert!((t - expected).abs() < 1e-8);
    let edge = sphere_poly(vec3(-1., 0.28, 0.), r, v, &poly).unwrap();
    assert!((edge - 0.93 / 200.).abs() < 1e-8);
    world.add_body(slab).unwrap();
    world
        .add_body(Body {
            position: vec3(-1., 0.28, 0.28),
            velocity: Vec3::X * 200.,
            ..sphere(r)
        })
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(20)).unwrap();
    assert_eq!(solver.bodies()[1].position, vec3(3., 0.28, 0.28));
}

#[test]
fn thin_rotated_wall_stops_fast_spheres_boxes_and_convex_hulls() {
    for hull_wall in [false, true] {
        for kind in 0..3 {
            let mut world = fast_world();
            let q = Quat::from_scaled_axis(vec3(-0.2, 0.48, 0.32));
            let axis = q * Vec3::X;
            let half = vec3(0.002, 0.75, 0.75);
            let mut slab = wall(half);
            if hull_wall {
                slab.shape = world
                    .convex_shape(&geometry::cuboid(half * 2.).unwrap())
                    .unwrap();
            }
            slab.rotation = q;
            world.add_body(slab).unwrap();
            let dims = vec3(0.05, 0.24, 0.08);
            let shape = match kind {
                0 => Shape::Sphere { radius: dims.x },
                1 => Shape::Box { half: dims },
                _ => world
                    .convex_shape(&geometry::cuboid(dims * 2.).unwrap())
                    .unwrap(),
            };
            world
                .add_body(Body {
                    shape,
                    position: -axis * 2.,
                    velocity: axis * 300.,
                    rotation: q,
                    restitution: 0.8,
                    friction: 0.,
                    ..Default::default()
                })
                .unwrap();
            let mut solver = world.solver().unwrap();
            solver.seek(Duration::from_millis(20)).unwrap();
            let b = solver.bodies()[1];
            // Hit the -X side at -0.052, then rebound through 80% of the
            // distance the center would otherwise have covered past it.
            assert!(
                (b.position.dot(axis) + 0.052 + 4.052 * 0.8).abs() < 0.002,
                "{kind}, {b:?}"
            );
            assert!(b.velocity.abs_diff_eq(-axis * 240., 0.05), "{kind}, {b:?}");
        }
    }
}

#[test]
fn ballistic_floor_bounce_matches_quadratic_reference() {
    let mut world = fast_world();
    world.floor = Some(Default::default());
    world.gravity = Vec3::NEG_Y * 10.;
    world
        .add_body(Body {
            position: Vec3::Y * 1.05,
            velocity: Vec3::NEG_Y * 100.,
            ..sphere(0.05)
        })
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(20)).unwrap();
    let body = solver.bodies()[0];
    let speed = (10000f64 + 20.).sqrt();
    let tail = 0.02 - 2. / (speed + 100.);
    let y = 0.05 + speed * tail - 5. * tail * tail;
    assert!((f64::from(body.position.y) - y).abs() < 1e-5, "{body:?}");
    assert!((f64::from(body.velocity.y) - (speed - 10. * tail)).abs() < 1e-4);
}

#[test]
fn rapid_bounces_consume_the_whole_tick_and_preserve_slide() {
    let mut world = fast_world();
    for s in [-1., 1.] {
        world
            .add_body(Body {
                position: Vec3::X * (0.31 * s),
                ..wall(vec3(0.01, 0.5, 2.))
            })
            .unwrap();
    }
    world
        .add_body(Body {
            velocity: vec3(212., 0., 60.),
            ..sphere(0.05)
        })
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(20)).unwrap();
    let b = solver.bodies()[2];
    assert!(b.position.abs_diff_eq(vec3(0.24, 0., 1.2), 0.0001), "{b:?}");
    assert_eq!(b.velocity, vec3(212., 0., 60.));
    world.ccd.as_mut().unwrap().max_substeps = 2;
    let mut limited = world.solver().unwrap();
    assert_eq!(
        limited.seek(Duration::from_millis(20)),
        Err(RigidError::CcdBudget)
    );
    limited.seek(Duration::from_micros(500)).unwrap();
    assert!((limited.bodies()[2].position.x - 0.106).abs() < 1e-5);
}

#[test]
fn rotating_bar_intercepts_sphere_between_disjoint_endpoint_poses() {
    let mut world = fast_world();
    world
        .add_body(Body {
            mass: 0.,
            position: vec3(0.68, 0.45, 0.),
            ..sphere(0.05)
        })
        .unwrap();
    world
        .add_body(Body {
            mass: 1.,
            angular_velocity: Vec3::Z * 80.,
            ..wall(vec3(1., 0.08, 0.08))
        })
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(20)).unwrap();
    let bar = solver.bodies()[1];
    assert!(bar.velocity.length() > 10., "{bar:?}");
    assert!(bar.angular_velocity.z < 60.);
}

#[test]
fn moving_sat_matches_reference_against_skew_thin_boxes() {
    let world = fast_world();
    let a = Body {
        position: vec3(-0.07, -2., 0.12),
        rotation: Quat::from_scaled_axis(vec3(0.5, 0.31, -0.12)),
        velocity: Vec3::Y * 400.,
        mass: 1.,
        ..wall(vec3(0.9, 0.04, 0.03))
    };
    let b = Body {
        rotation: Quat::from_scaled_axis(vec3(0.3, 0.14, 0.71)),
        ..wall(vec3(0.05, 0.015, 0.65))
    };
    let [p, q] = [a, b].map(|body| {
        let mut pose = Posed::new(&world, body).unwrap().unwrap();
        pose.update(body, 0);
        pose
    });
    let t = poly_time(&p, &q, a.velocity.as_dvec3()).unwrap();
    // Independent reference using the native OBB overlap routine.
    let touches = |time: f64| {
        let mut moved = a;
        moved.position += a.velocity * time as f32;
        let mut hits = Vec::new();
        collision::pair(0, 1, &[moved, b], &mut hits);
        !hits.is_empty()
    };
    let mut hi = (0..1001)
        .map(|i| i as f64 / 100000.)
        .find(|&time| touches(time))
        .unwrap();
    let mut lo = hi - 0.00001;
    for _ in 0..20 {
        let mid = (lo + hi) * 0.5;
        if touches(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    assert!((t - hi).abs() < 1e-8, "{t} vs {hi}");
}

#[test]
fn settings_are_validated() {
    let mut world = fast_world();
    world.ccd.as_mut().unwrap().motion_fraction = f32::NAN;
    assert!(matches!(world.solver(), Err(RigidError::Settings)));
    world.ccd = Some(CcdOptions {
        max_substeps: 0,
        ..Default::default()
    });
    assert!(matches!(world.solver(), Err(RigidError::Settings)));
}

#[test]
fn sphere_reflects_from_the_sloping_face_of_a_triangular_prism() {
    use glam::vec2;
    let mut world = fast_world();
    let mesh = geometry::extrude(&[vec2(-0.2, -0.4), vec2(0.4, 0.), vec2(-0.2, 0.4)], 0.6).unwrap();
    let shape = world.convex_shape(&mesh).unwrap();
    world
        .add_body(Body {
            shape,
            mass: 0.,
            ..Default::default()
        })
        .unwrap();
    let origin = vec3(1., 0.3, 0.);
    let incoming = Vec3::NEG_X * 100.;
    world
        .add_body(Body {
            position: origin,
            velocity: incoming,
            ..sphere(0.05)
        })
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(20)).unwrap();
    let b = solver.bodies()[1];
    // The support line is x + 1.5y = 0.4. Offset it by the sphere radius.
    let n = vec3(1., 1.5, 0.).normalize();
    let t = (1. + 1.5 * origin.y - 0.4 - 0.05 * 3.25f32.sqrt()) / 100.;
    let expected = incoming - 2. * n * incoming.dot(n);
    let final_position = origin + incoming * t + expected * (0.02 - t);
    assert!(b.velocity.abs_diff_eq(expected, 0.001), "{b:?}");
    assert!(b.position.abs_diff_eq(final_position, 0.0001), "{b:?}");
}

#[test]
fn tick_impulses_are_not_replayed_at_impact_boundaries() {
    let mut world = fast_world();
    world.add_body(wall(vec3(0.01, 0.2, 0.2))).unwrap();
    let release = Duration::from_millis(20);
    let end = Duration::from_millis(40);
    let i = world
        .add_body(Body {
            position: Vec3::NEG_X * 0.5,
            release,
            ..sphere(0.05)
        })
        .unwrap();
    world
        .impulse(i, release, Vec3::ZERO, Vec3::X * 100.)
        .unwrap();
    world.impulse(i, end, Vec3::ZERO, Vec3::X * 125.).unwrap();
    let mut solver = world.solver().unwrap();
    for _ in 0..2 {
        solver.seek(Duration::from_millis(19)).unwrap();
        assert_eq!(solver.bodies()[i].position.x, -0.5);
        solver.seek(Duration::from_millis(26)).unwrap();
        assert_eq!(solver.bodies()[i].velocity.x, -100.);
        solver.seek(end).unwrap();
        let b = solver.bodies()[i];
        assert!((b.position.x + 1.62).abs() < 0.0001, "{b:?}");
        assert_eq!(b.velocity.x, 25.);
    }
}

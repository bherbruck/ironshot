use super::*;
use crate::{Material, geometry};
use glam::vec3;

fn ball(position: Vec3) -> Body {
    Body {
        position,
        shape: Shape::Sphere { radius: 0.5 },
        ..Default::default()
    }
}

fn space() -> World {
    World {
        gravity: Vec3::ZERO,
        floor: None,
        ..Default::default()
    }
}

#[test]
fn deterministic_seek_replays_staged_release_and_impulses() {
    let mut world = World::default();
    let start = Duration::from_millis(250);
    let body = Body {
        release: start,
        position: Vec3::Y * 2.,
        ..Default::default()
    };
    let id = world.add_body(body).unwrap();
    world
        .impulse(id, start, Vec3::X * 0.25, Vec3::Z * 2.)
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(249)).unwrap();
    assert_eq!(solver.bodies(), &[body]);
    solver.seek(start).unwrap();
    let launched = solver.bodies()[id];
    assert_eq!(launched.velocity, Vec3::Z * 2.);
    assert!(launched.angular_velocity.abs_diff_eq(-Vec3::Y * 3., 1e-6));
    let finish = Duration::from_millis(1703);
    solver.seek(finish).unwrap();
    let first = solver.bodies()[id];
    assert!(first.position.z > 1.);
    solver.seek(Duration::from_millis(17)).unwrap();
    solver.seek(Duration::from_millis(987)).unwrap();
    solver.seek(finish).unwrap();
    assert_eq!(first, solver.bodies()[id]);
    let mut direct = world.solver().unwrap();
    direct.seek(finish).unwrap();
    assert_eq!(first, direct.bodies()[id]);
}

#[test]
fn three_box_stack_rests_on_the_floor() {
    let mut world = World {
        iterations: 20,
        ..Default::default()
    };
    for i in 0..3 {
        world
            .add_body(Body {
                position: Vec3::Y * (0.5 + i as f32),
                ..Default::default()
            })
            .unwrap();
    }
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_secs(2)).unwrap();
    for (i, b) in solver.bodies().iter().enumerate() {
        let expected = Vec3::Y * (0.5 + i as f32);
        assert!(b.position.distance(expected) < 0.03, "{i}: {b:?}");
        assert!(b.velocity.length() < 0.05, "{i}: {b:?}");
        assert!(b.angular_velocity.length() < 0.05, "{i}: {b:?}");
    }
}

#[test]
fn rough_floor_converts_sliding_to_spin() {
    let run = |friction| {
        let mut world = World::default();
        let mut body = ball(Vec3::Y * 0.5);
        body.friction = friction;
        body.velocity = Vec3::X * 2.;
        world.add_body(body).unwrap();
        let mut solver = world.solver().unwrap();
        solver.seek(Duration::from_secs(1)).unwrap();
        solver.bodies()[0]
    };
    let smooth = run(0.);
    let rough = run(0.8);
    assert_eq!(smooth.velocity.x, 2.);
    assert_eq!(smooth.angular_velocity, Vec3::ZERO);
    assert!(rough.velocity.x < 1.5 && rough.velocity.x > 1.4);
    assert!(rough.angular_velocity.z < -2.7);
    assert!((rough.velocity.x + rough.angular_velocity.z * 0.5).abs() < 0.01);
}

#[test]
fn sphere_restitution_conserves_pair_momentum() {
    let mut world = space();
    for dir in [-1., 1.] {
        let mut body = ball(Vec3::X * dir);
        body.velocity = -Vec3::X * dir * 2.;
        body.restitution = 0.75;
        world.add_body(body).unwrap();
    }
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(400)).unwrap();
    let b = solver.bodies();
    assert!(b[0].velocity.abs_diff_eq(Vec3::NEG_X * 1.5, 1e-5));
    assert!((b[0].velocity + b[1].velocity).length() < 1e-6);
}

#[test]
fn sphere_hits_rotated_static_box_in_either_order() {
    let rotation = Quat::from_rotation_z(0.63);
    let axis = rotation * Vec3::Y;
    let slab = Body {
        shape: Shape::Box {
            half: vec3(2., 0.1, 2.),
        },
        rotation,
        mass: 0.,
        ..Default::default()
    };
    let moving = Body {
        velocity: -axis * 3.,
        restitution: 1.,
        ..ball(axis * 1.2)
    };
    for pair in [[slab, moving], [moving, slab]] {
        let mut world = space();
        for b in pair {
            world.add_body(b).unwrap();
        }
        let mut solver = world.solver().unwrap();
        solver.seek(Duration::from_millis(350)).unwrap();
        for b in solver.bodies() {
            if b.mass == 0. {
                assert_eq!(*b, slab);
            } else {
                assert!(b.velocity.abs_diff_eq(axis * 3., 1e-4), "{b:?}");
            }
        }
    }
}

#[test]
fn off_center_box_collision_spins_and_conserves_linear_momentum() {
    let mut world = space();
    let a = Body {
        position: vec3(-1.4, 0.29, 0.18),
        velocity: Vec3::X * 5.,
        mass: 2.,
        rotation: Quat::from_axis_angle(vec3(0.2, 1., 0.4).normalize(), 0.54),
        ..Default::default()
    };
    let b = Body {
        position: vec3(1.1, -0.12, 0.),
        velocity: -Vec3::X,
        rotation: Quat::from_rotation_x(0.42),
        ..Default::default()
    };
    let momentum = a.mass * a.velocity + b.mass * b.velocity;
    world.add_body(a).unwrap();
    world.add_body(b).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(530)).unwrap();
    let state = solver.bodies();
    assert!(state[1].velocity.x > 0.);
    assert!(state[1].angular_velocity.length() > 0.2);
    let after = state[0].mass * state[0].velocity + state[1].mass * state[1].velocity;
    assert!(after.abs_diff_eq(momentum, 1e-4));
}

#[test]
fn freely_spinning_asymmetric_body_preserves_angular_momentum() {
    let mut world = space();
    let b = Body {
        angular_velocity: vec3(2., 1., 3.),
        shape: Shape::Box {
            half: vec3(0.7, 0.4, 0.25),
        },
        ..Default::default()
    };
    world.add_body(b).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_secs(1)).unwrap();
    let after = solver.bodies()[0];
    let momentum =
        |b: Body| b.rotation * (b.inertia() * (b.rotation.conjugate() * b.angular_velocity));
    assert!(
        momentum(after).abs_diff_eq(momentum(b), 0.0002),
        "{:?} {:?}",
        momentum(after),
        momentum(b)
    );
}

#[test]
fn scene_attachment_tracks_ids_preserves_scale_and_checks_missing_parts() {
    let mut scene = Scene::default();
    let mut world = space();
    let initial = Mat4::from_scale_rotation_translation(
        vec3(-2., 0.5, 1.8),
        Quat::from_rotation_z(0.4),
        vec3(4., 2., 1.),
    );
    for m in [Mat4::IDENTITY, initial] {
        scene.push(
            Instance::new(geometry::cuboid(Vec3::ONE).unwrap(), Material::default())
                .with_transform(m),
        );
        let part = scene.instances.last().unwrap();
        let mut body = Body::from_box(part, 1.).unwrap();
        body.velocity = Vec3::X;
        world.attach(part, body).unwrap();
    }
    scene.instances.reverse();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_secs(1)).unwrap();
    solver.apply(&mut scene).unwrap();
    let expected = Mat4::from_translation(Vec3::X) * initial;
    assert!(scene.instances[0].transform.abs_diff_eq(expected, 1e-4));
    scene.instances.remove(0);
    let before = scene.instances[0].transform;
    solver.seek(Duration::ZERO).unwrap();
    assert_eq!(solver.apply(&mut scene), Err(RigidError::Binding(2)));
    assert_eq!(scene.instances[0].transform, before);
}

#[test]
fn invalid_state_is_rejected_before_integration() {
    let mut world = World::default();
    assert_eq!(
        world.add_body(Body {
            mass: -1.,
            ..Default::default()
        }),
        Err(RigidError::Body)
    );
    assert_eq!(
        world.add_body(Body {
            shape: Shape::Sphere { radius: f32::NAN },
            ..Default::default()
        }),
        Err(RigidError::Body)
    );
    let fixed = world
        .add_body(Body {
            mass: 0.,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        world.impulse(fixed, Duration::ZERO, Vec3::ZERO, Vec3::Y),
        Err(RigidError::Impulse)
    );
    let mut solver = world.solver().unwrap();
    assert_eq!(solver.seek(Duration::MAX), Err(RigidError::Time));
    world.iterations = 0;
    assert!(matches!(world.solver(), Err(RigidError::Settings)));
}

#[test]
fn multiple_visual_parts_preserve_their_spacing_and_materials() {
    let mut scene = Scene::default();
    let mut world = space();
    let rotation = Quat::from_axis_angle(vec3(0.65, 0.01, 0.45).normalize(), 1.214);
    let mesh = std::sync::Arc::new(geometry::cuboid(Vec3::ONE).unwrap());
    let center = vec3(3., -2., 1.);
    for x in [-0.5, 0.5] {
        let pose = Mat4::from_rotation_translation(rotation, center + rotation * Vec3::X * x);
        scene.push(Instance::new(mesh.clone(), Material::default()).with_transform(pose));
    }
    let body = Body {
        position: center,
        rotation,
        angular_velocity: Vec3::Y,
        velocity: Vec3::X,
        shape: Shape::Box {
            half: vec3(1., 0.5, 0.5),
        },
        ..Default::default()
    };
    let index = world.attach(&scene.instances[0], body).unwrap();
    assert_eq!(
        world.attach(&scene.instances[0], body),
        Err(RigidError::Binding(1))
    );
    world.bind(index, &scene.instances[1]).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(750)).unwrap();
    solver.apply(&mut scene).unwrap();
    scene.validate().unwrap();
    let a = scene.instances[0].transform.w_axis.truncate();
    let b = scene.instances[1].transform.w_axis.truncate();
    assert!((a.distance(b) - 1.).abs() < 1e-5);
    assert!(((a + b) * 0.5).distance(center + Vec3::X * 0.75) < 1e-4);
    assert_eq!(solver.bodies().len(), 1);
    assert!(std::sync::Arc::ptr_eq(&mesh, &scene.instances[0].mesh));
}

#[test]
fn rotated_drops_remain_finite_and_clear_the_floor() {
    let mut world = World::default();
    for i in 0..8 {
        let x = (i % 4) as f32;
        let z = (i / 4) as f32;
        let t = i as f32;
        let body = Body {
            shape: Shape::Box {
                half: vec3(0.3, 0.15, 0.25),
            },
            position: vec3(x * 1.4, 2. + 0.1 * t, z * 1.5),
            rotation: Quat::from_axis_angle(vec3(1., 0.3, 0.55).normalize(), 0.4 * t),
            angular_velocity: vec3(0.25 * t, -1.2, 0.2 * t),
            restitution: 0.18,
            ..Default::default()
        };
        world.add_body(body).unwrap();
    }
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_secs(2)).unwrap();
    for (i, &body) in solver.bodies().iter().enumerate() {
        let bounds = collision::Bounds::new(i, body);
        assert!(body.finite() && bounds.min.y > -0.003, "{body:?}");
    }
}

#[test]
fn rotated_hull_clears_the_floor_at_its_long_end() {
    let mut world = World::default();
    let mesh = geometry::cuboid(vec3(2., 0.4, 0.6)).unwrap();
    let shape = world.convex_shape(&mesh).unwrap();
    let Shape::Convex(id) = shape else {
        unreachable!()
    };
    let expected = Mat3::from_diagonal(vec3(0.52, 4.36, 4.16) / 12.);
    assert!(world.hulls[id.0].inertia.abs_diff_eq(expected, 1e-6));
    world
        .add_body(Body {
            shape,
            position: Vec3::Y * 1.35,
            rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        })
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(500)).unwrap();
    let b = solver.bodies()[0];
    assert!((b.position.y - 1.).abs() < 0.001, "{b:?}");
    assert!(b.velocity.length() < 0.01);
}

#[test]
fn tilted_hull_reflects_spheres_boxes_and_other_hulls() {
    for tilt in [-0.5, 0.5] {
        for case in 0..3 {
            let mut world = space();
            let rotation = Quat::from_rotation_z(tilt);
            let axis = rotation * Vec3::Y;
            let mesh = geometry::cuboid(vec3(1., 0.25, 1.)).unwrap();
            let shape = world.convex_shape(&mesh).unwrap();
            world
                .add_body(Body {
                    shape,
                    rotation,
                    mass: 0.,
                    ..Default::default()
                })
                .unwrap();
            let shape = match case {
                0 => Shape::Sphere { radius: 0.5 },
                1 => Shape::Box {
                    half: Vec3::splat(0.5),
                },
                _ => world
                    .convex_shape(&geometry::cuboid(Vec3::ONE).unwrap())
                    .unwrap(),
            };
            world
                .add_body(Body {
                    shape,
                    rotation,
                    position: axis,
                    velocity: -2. * axis,
                    restitution: 1.,
                    friction: 0.,
                    ..Default::default()
                })
                .unwrap();
            let mut solver = world.solver().unwrap();
            solver.seek(Duration::from_millis(300)).unwrap();
            let b = solver.bodies()[1];
            assert!(b.velocity.abs_diff_eq(2. * axis, 0.01), "{b:?}");
            assert!(b.angular_velocity.length() < 0.01);
        }
    }
}

#[test]
fn hull_must_be_closed_and_centered() {
    let mut world = space();
    let mesh = geometry::cuboid(Vec3::ONE).unwrap();
    let open = crate::Mesh::new(mesh.positions().to_vec(), mesh.indices()[1..].to_vec()).unwrap();
    let offset = crate::Mesh::new(
        mesh.positions()
            .iter()
            .map(|&p| p + 0.2 * Vec3::Z)
            .collect(),
        mesh.indices().to_vec(),
    )
    .unwrap();
    for invalid in [open, offset] {
        assert_eq!(world.convex_shape(&invalid), Err(RigidError::Hull));
    }
}

#[test]
fn skew_hull_edges_agree_with_the_oriented_box_solver() {
    let mut world = space();
    let half = vec3(0.8, 0.13, 0.2);
    let shape = world
        .convex_shape(&geometry::cuboid(2. * half).unwrap())
        .unwrap();
    let mut bodies = [Body {
        shape,
        ..Default::default()
    }; 2];
    let mut poses = bodies.map(|b| convex::Posed::new(&world, b).unwrap());
    for i in 1..500 {
        let angle = i as f32 * 0.14;
        bodies[0].rotation = Quat::from_rotation_y(angle) * Quat::from_rotation_z(angle * 1.82);
        bodies[1].rotation = Quat::from_rotation_x(angle * 2.35);
        bodies[1].position = vec3(0.65, 0.38 * angle.cos(), 0.47 * (angle * 0.4).sin());
        for (j, pose) in poses.iter_mut().enumerate() {
            pose.as_mut().unwrap().update(bodies[j], j);
        }
        let mut actual = vec![];
        convex::pair(0, 1, &bodies, &poses, &mut actual);
        let mut expected = vec![];
        let boxes = bodies.map(|b| Body {
            shape: Shape::Box { half },
            ..b
        });
        collision::pair(0, 1, &boxes, &mut expected);
        assert_eq!(actual.is_empty(), expected.is_empty(), "pose {i}");
        if !actual.is_empty() {
            // The native box solver biases a tie by 0.2% toward a face.
            // Check separation distance even if a different axis wins.
            let depth = |n: Vec3| {
                let radius = |q: Quat| half.dot((q.conjugate() * n).abs());
                radius(bodies[0].rotation) + radius(bodies[1].rotation) + n.dot(bodies[1].position)
            };
            let a = depth(actual[0].normal);
            let b = depth(expected[0].normal);
            assert!(
                (a - b).abs() <= b * 0.0021 + 5e-6,
                "pose {i}, depth {a} vs {b}"
            );
        }
    }
}

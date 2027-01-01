//! Mechanical sweeps whose endpoint poses are both completely clear.
use ironshot::{
    Transform,
    animation::{Channel, Keyframe},
    geometry,
    glam::{Mat4, Quat, Vec3, vec3},
    rigid::{self, Body, CcdOptions, Shape},
    simulation::{self, MeshCollider, Particle},
};
use std::time::Duration;
const TICK: Duration = Duration::from_millis(50);

fn rotor(kind: u8, half: f32, speed: f32, center: Vec3) -> rigid::World {
    let mut world = rigid::World::default();
    world.gravity = Vec3::ZERO;
    world.floor = None;
    world.ticks_per_second = 20;
    world.ccd = Some(CcdOptions {
        max_substeps: 96,
        motion_fraction: 0.35,
    });
    let dims = vec3(1., half, 0.045);
    let mesh = geometry::cuboid(dims * 2.).unwrap();
    let shape = match kind {
        0 => Shape::Box { half: dims },
        1 => world.convex_shape(&mesh).unwrap(),
        _ => world.mesh_shape(&mesh).unwrap(),
    };
    world
        .add_body(Body {
            shape,
            position: center,
            angular_velocity: speed * Vec3::Z,
            friction: 0.,
            ..Default::default()
        })
        .unwrap();
    world
}

fn direction(t: f32) -> Vec3 {
    vec3(t.cos(), t.sin(), 0.)
}
fn probe(world: &mut rigid::World, position: Vec3, velocity: Vec3) {
    world
        .add_body(Body {
            shape: Shape::Sphere { radius: 0.02 },
            mass: 0.015,
            position,
            velocity,
            friction: 0.,
            restitution: 0.1,
            ..Default::default()
        })
        .unwrap();
}

#[test]
fn a_thin_turning_part_meets_an_incoming_ball_after_half_a_revolution() {
    let angle = 4.;
    let omega = 100.;
    let half = 0.0008;
    let mut lo = 0.038;
    let mut hi = 0.04;
    for _ in 0..28 {
        let t = (lo + hi) * 0.5;
        let gap = (1.35 - 12. * t) * f32::sin(angle - omega * t) - 0.02 - half;
        if gap > 0. {
            lo = t;
        } else {
            hi = t;
        }
    }
    for kind in 0..3 {
        let mut world = rotor(kind, half, omega, Vec3::ZERO);
        probe(&mut world, direction(angle) * 1.35, -12. * direction(angle));
        let mut solver = world.solver().unwrap();
        solver.seek(TICK).unwrap();
        let hit = solver
            .impacts()
            .first()
            .expect("rotor must strike on second pass");
        assert!(
            (hit.time.as_secs_f32() - hi).abs() < 2e-6,
            "{kind} {hit:?}, expected {hi}"
        );
        let state = solver.bodies().to_vec();
        assert!(state[1].velocity.length() > 60.);
        let impulse = solver.impacts().to_vec();
        solver.seek(Duration::from_millis(36)).unwrap();
        assert!(solver.impacts().is_empty());
        solver.seek(TICK).unwrap();
        assert_eq!(state, solver.bodies());
        assert_eq!(impulse, solver.impacts());
    }
}

#[test]
fn grazing_the_tip_is_distinct_from_a_radial_miss() {
    let h = 0.003_f32;
    let r = 1_f32.hypot(h);
    let theta = 0.15;
    for kind in 0..3 {
        for delta in [-0.00015, 0.00015] {
            let mut world = rotor(kind, h, 6., Vec3::ZERO);
            let d = r + 0.02 + delta;
            probe(&mut world, direction(theta) * d, Vec3::ZERO);
            let mut solver = world.solver().unwrap();
            solver.seek(TICK).unwrap();
            if delta < 0. {
                let hit = solver
                    .impacts()
                    .first()
                    .expect("the arc bows outside its chord");
                let arc = ((r * r + d * d - 0.02 * 0.02) / (2. * r * d))
                    .clamp(-1., 1.)
                    .acos();
                let expected = (theta - h.atan() - arc) / 6.;
                assert!(
                    (hit.time.as_secs_f32() - expected).abs() < 1e-5,
                    "{kind} {hit:?} expected {expected}"
                );
            } else {
                assert!(solver.impacts().is_empty());
                assert_eq!(solver.bodies()[1].velocity, Vec3::ZERO);
            }
        }
    }
}

#[test]
fn rotating_tip_meets_floor_between_two_higher_poses() {
    let h = 0.003_f32;
    let r = 1_f32.hypot(h);
    let height = r - 0.0002;
    let expected = ((height / r).asin() - h.atan()) / 37.;
    let mut world = rotor(2, h, -37., Vec3::Y * height);
    world.floor = rigid::World::default().floor;
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    let hit = solver.impacts().first().unwrap();
    assert_eq!(hit.b, None);
    assert!(
        (hit.time.as_secs_f32() - expected).abs() < 1e-5,
        "{hit:?} {expected}"
    );
    assert!(solver.bodies()[0].velocity.y > 0.);
}

fn blade() -> MeshCollider {
    let mut blade = MeshCollider::new(geometry::cuboid(vec3(0.8, 0.006, 0.09)).unwrap());
    blade.transform = Mat4::from_translation(Vec3::X * 0.6);
    blade.thickness = 0.02;
    blade.friction = 0.;
    blade
}
fn launch(surface: MeshCollider, p: Vec3) -> simulation::World {
    let mut world = simulation::World::default();
    world.gravity = Vec3::ZERO;
    world.damping = 0.;
    world.ticks_per_second = 20;
    world
        .add_particle(Particle {
            position: p,
            ..Default::default()
        })
        .unwrap();
    world.add_mesh(surface).unwrap();
    world
}

#[test]
fn finite_particle_sees_a_bowed_arc_and_its_instantaneous_speed() {
    let mut surface = blade();
    surface.angular_velocity = 6. * Vec3::Z;
    for offset in [-0.00015, 0.00015] {
        let d = 1_f32.hypot(0.003) + 0.02 + offset;
        let world = launch(surface.clone(), direction(0.15) * d);
        let mut solver = world.solver().unwrap();
        solver.seek(TICK).unwrap();
        let particle = solver.particles()[0];
        if offset < 0. {
            assert!(particle.velocity.length() > 0.5, "{particle:?}");
            assert!(solver.contact_stats().vertex_face > 0);
        } else {
            assert_eq!(particle.velocity, Vec3::ZERO);
            assert_eq!(solver.contact_stats().vertex_face, 0);
        }
    }
}

#[test]
fn a_spinning_blade_meets_the_middle_of_a_cross_pin() {
    for kind in 0..3 {
        let mut world = rotor(kind, 0.002, 6., Vec3::ZERO);
        world
            .add_body(Body {
                shape: Shape::Box {
                    half: vec3(0.002, 0.003, 0.4),
                },
                mass: 0.04,
                position: direction(0.15) * 0.72,
                friction: 0.,
                ..Default::default()
            })
            .unwrap();
        let mut solver = world.solver().unwrap();
        solver.seek(TICK).unwrap();
        let hit = solver.impacts().first().expect("edge crossing");
        assert!(
            (0.023..0.026).contains(&hit.time.as_secs_f32()),
            "{kind} {hit:?}"
        );
        assert!(solver.bodies()[1].velocity.y > 1.);
    }
}

#[test]
fn a_rotating_tip_pushes_the_interior_of_a_cloth_face() {
    let mut surface = MeshCollider::new(geometry::cuboid(vec3(0.08, 0.007, 0.05)).unwrap());
    surface.transform = Mat4::from_translation(vec3(0.58, -0.09, -0.36));
    surface.angular_velocity = Vec3::Z * 6.;
    let mut world = simulation::World::cloth(simulation::ClothGrid {
        cols: 1,
        rows: 1,
        width: 2.,
        depth: 2.,
        center: Vec3::ZERO,
        ..Default::default()
    })
    .unwrap();
    world.gravity = Vec3::ZERO;
    world.damping = 0.;
    world.ticks_per_second = 20;
    world.add_mesh(surface).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    let stats = solver.contact_stats();
    assert!(stats.face_vertex > 0 && stats.vertex_face == 0, "{stats:?}");
    assert!(solver.particles().iter().any(|p| p.velocity.y > 1.));
}

#[test]
fn an_unwrapped_turn_and_a_keyed_turn_produce_the_same_tip_velocity() {
    let omega = std::f32::consts::TAU / 0.05;
    let mut spinning = blade();
    spinning.angular_velocity = Vec3::Z * omega;
    let mut keyed = blade();
    keyed.motion = Some(
        Channel::new((0..=4).map(|i| {
            let t = TICK * i / 4;
            Keyframe::new(
                t,
                Transform {
                    rotation: Quat::from_rotation_z(omega * t.as_secs_f32()),
                    ..Default::default()
                },
            )
        }))
        .unwrap(),
    );
    let mut states = Vec::new();
    for surface in [spinning, keyed] {
        let world = launch(surface, direction(4.5) * 0.75);
        let mut solver = world.solver().unwrap();
        solver.seek(TICK / 2).unwrap();
        assert_eq!(solver.particles()[0].velocity, Vec3::ZERO);
        solver.seek(TICK).unwrap();
        let particle = solver.particles()[0];
        assert!(particle.velocity.length() > 80., "{particle:?}");
        states.push(particle);
        solver.seek(Duration::ZERO).unwrap();
        solver.seek(TICK).unwrap();
        assert_eq!(particle, solver.particles()[0]);
    }
    assert!(
        states[0].velocity.abs_diff_eq(states[1].velocity, 0.02),
        "{states:?}"
    );
}

use ironshot::{
    geometry::sdf::Sdf,
    glam::{Vec3, vec3},
    rigid::{Body, CcdOptions, Shape, World},
    smoke::{CouplingError, GasBody, Plume, PressureImpulse, Source},
};
use std::time::Duration;

fn fixture(body: Body) -> (Plume, World, GasBody) {
    let plume = Plume {
        cells: [24, 16, 12],
        min: vec3(-0.72, -0.48, -0.36),
        cell_size: 0.06,
        ticks_per_second: 40,
        pressure_iterations: 24,
        sources: Vec::new(),
        vorticity: 0.,
        drag: 0.,
        ..Default::default()
    };
    let mut world = World::default();
    world.ticks_per_second = plume.ticks_per_second;
    world.floor = None;
    world.ccd = Some(CcdOptions::default());
    world.gravity = Vec3::ZERO;
    let half = vec3(0.065, 0.19, 0.13);
    let id = world
        .add_body(Body {
            shape: Shape::Box { half },
            ..body
        })
        .unwrap();
    let shape = Sdf::rounded_box(Vec3::ZERO, half, 0.).unwrap();
    (plume, world, GasBody::new(id, shape, half.length()))
}

#[test]
fn off_axis_jet_turns_a_free_vane_and_seeks_replay() {
    let (mut plume, world, link) = fixture(Body {
        mass: 0.025,
        ..Default::default()
    });
    plume.sources.push(Source {
        center: vec3(-0.2, 0.135, 0.),
        radius: 0.12,
        velocity: Vec3::X * 5.,
        turbulence: 0.,
        heat: 0.,
        ..Default::default()
    });
    let links = [link];
    let mut shot = plume.coupled(&world, &links, 1.2).unwrap();
    let time = Duration::from_millis(175);
    shot.seek(time).unwrap();
    let body = shot.rigid().bodies()[0];
    let load = shot.impulses()[0];
    let sample = shot.gas().sample(vec3(-0.12, 0.135, 0.));
    let stats = shot.gas().pressure_stats();
    assert!(
        body.position.x > 0.005 && body.rotation.z < -0.01,
        "{body:?}"
    );
    assert!(sample.density > 0.);
    shot.seek(Duration::from_millis(32)).unwrap();
    shot.seek(time).unwrap();
    assert_eq!(shot.rigid().bodies()[0], body);
    assert_eq!(shot.impulses()[0], load);
    assert_eq!(shot.gas().sample(vec3(-0.12, 0.135, 0.)), sample);
    assert_eq!(shot.gas().pressure_stats(), stats);
    shot.seek(Duration::ZERO).unwrap();
    assert_eq!(shot.impulses(), &[PressureImpulse::default()]);
    assert_eq!(shot.gas().pressure_stats(), None);
}

#[test]
fn a_fixed_support_carries_load_until_release() {
    let (mut plume, world, link) = fixture(Body {
        mass: 0.03,
        release: Duration::from_millis(50),
        ..Default::default()
    });
    plume.wind = Vec3::X;
    let links = [link];
    let mut shot = plume.coupled(&world, &links, 1.2).unwrap();
    shot.seek(Duration::from_millis(25)).unwrap();
    assert!(shot.impulses()[0].linear.x > 0.001);
    assert_eq!(shot.rigid().bodies()[0].velocity, Vec3::ZERO);
    shot.seek(Duration::from_millis(50)).unwrap();
    assert_eq!(shot.rigid().bodies()[0].velocity, Vec3::ZERO);
    shot.seek(Duration::from_millis(75)).unwrap();
    assert!(shot.rigid().bodies()[0].velocity.x > 0.);
    assert!((shot.impulses()[0].linear - 0.03 * shot.rigid().bodies()[0].velocity).length() < 1e-6);
}

#[test]
fn a_sealed_air_cell_can_stop_a_piston_without_an_open_neighbor() {
    // All six neighbors of the central cell are walls. The pressure
    // diagonal comes entirely from mobility of the positive X face.
    let plume = Plume {
        cells: [5; 3],
        min: Vec3::splat(-0.25),
        cell_size: 0.1,
        ticks_per_second: 40,
        pressure_iterations: 40,
        sources: vec![],
        obstacles: vec![Sdf::new(|p| {
            0.04 - p.length().min(p.distance(Vec3::X * 0.1))
        })],
        ..Default::default()
    };
    let mut world = World::default();
    world.ticks_per_second = 40;
    world.floor = None;
    world.gravity = Vec3::ZERO;
    let half = Vec3::splat(0.044);
    let id = world
        .add_body(Body {
            mass: 0.025,
            shape: Shape::Box { half },
            position: Vec3::X * 0.1,
            velocity: -0.5 * Vec3::X,
            ..Default::default()
        })
        .unwrap();
    let field = Sdf::rounded_box(Vec3::ZERO, half, 0.).unwrap();
    let links = [GasBody::new(id, field, half.length())];
    let mut shot = plume.coupled(&world, &links, 1.2).unwrap();
    shot.seek(Duration::from_millis(25)).unwrap();
    assert_eq!(shot.gas().pressure_stats().unwrap().solid_cells, 124);
    assert!(shot.rigid().bodies()[id].velocity.length() < 1e-5);
    assert!((shot.impulses()[id].linear.x - 0.0125).abs() < 1e-6);
}

#[test]
fn a_pressure_pulse_crosses_a_gap_between_two_free_parts() {
    let (plume, mut world, left) = fixture(Body {
        position: -0.13 * Vec3::X,
        velocity: 1.4 * Vec3::X,
        mass: 0.08,
        ..Default::default()
    });
    let mut right = left.clone();
    right.body = world
        .add_body(Body {
            position: 0.13 * Vec3::X,
            shape: Shape::Box {
                half: vec3(0.065, 0.19, 0.13),
            },
            mass: 0.08,
            ..Default::default()
        })
        .unwrap();
    // The wall owner index on the fluid grid need not be the rigid ID.
    let links = [right, left];
    let mut shot = plume.coupled(&world, &links, 1.2).unwrap();
    shot.seek(Duration::from_millis(25)).unwrap();
    assert!(shot.rigid().impacts().is_empty());
    let loads = shot.impulses();
    assert!(
        loads[0].linear.x < -1e-3 && loads[1].linear.x > 1e-3,
        "{loads:?}"
    );
    for (id, start_speed) in [1.4, 0.].into_iter().enumerate() {
        let body = shot.rigid().bodies()[id];
        let change = (body.velocity - Vec3::X * start_speed) * body.mass;
        assert!(change.abs_diff_eq(loads[id].linear, 1e-6));
    }
}

#[test]
fn pressure_motion_can_drive_a_rigid_collision() {
    let (mut plume, mut world, link) = fixture(Body {
        mass: 0.015,
        ..Default::default()
    });
    plume.wind = 2.5 * Vec3::X;
    let stop = world
        .add_body(Body {
            mass: 0.,
            position: 0.16 * Vec3::X,
            shape: Shape::Box {
                half: vec3(0.04, 0.33, 0.2),
            },
            ..Default::default()
        })
        .unwrap();
    let links = [link];
    let mut shot = plume.coupled(&world, &links, 1.2).unwrap();
    let mut found = false;
    for tick in 1..=12 {
        shot.seek(Duration::from_millis(tick * 25)).unwrap();
        assert_eq!(shot.impulses()[stop], PressureImpulse::default());
        if let Some(hit) = shot
            .rigid()
            .impacts()
            .iter()
            .find(|c| c.normal_impulse > 0.)
        {
            assert_eq!(hit.a, 0);
            assert_eq!(hit.b, Some(stop));
            assert!(hit.time >= Duration::from_millis((tick - 1) * 25));
            assert!(hit.time <= Duration::from_millis(tick * 25));
            found = true;
            break;
        }
    }
    assert!(found);
}

#[test]
fn synchronized_outlet_tracks_pose_and_scheduled_impulse_across_substeps() {
    let (plume, mut world, mut link) = fixture(Body {
        mass: 2.,
        velocity: Vec3::X * 2.,
        ..Default::default()
    });
    let injected = Vec3::Y * 0.08;
    world
        .impulse(0, Duration::from_millis(25), Vec3::ZERO, injected)
        .unwrap();
    link.sources.push(Source {
        center: Vec3::Y * 0.265,
        radius: 0.11,
        turbulence: 0.,
        ..Default::default()
    });
    let links = [link];
    let mut shot = plume.coupled(&world, &links, 1.2).unwrap();
    shot.seek(Duration::from_millis(25)).unwrap();
    let body = shot.rigid().bodies()[0];
    assert!(shot.gas().pressure_stats().unwrap().substeps >= 2);
    assert!(
        shot.gas()
            .sample(body.position + body.rotation * links[0].sources[0].center)
            .density
            > 0.1
    );
    assert_eq!(
        shot.gas().obstacle_velocity(body.position),
        Some(body.velocity)
    );
    let total = shot.impulses()[0].linear + injected + 4. * Vec3::X;
    assert!(
        total.abs_diff_eq(body.mass * body.velocity, 1e-6),
        "{body:?}, {total}"
    );
}

#[test]
fn invalid_configuration_and_unresolved_motion_are_explicit_errors() {
    let (mut plume, world, link) = fixture(Body {
        velocity: Vec3::X * 90.,
        ..Default::default()
    });
    let links = [link];
    assert!(matches!(
        plume.coupled(&world, &links, 0.),
        Err(CouplingError::Density)
    ));
    assert!(matches!(
        plume.coupled(&world, &[links[0].clone(), links[0].clone()], 1.),
        Err(CouplingError::Boundary)
    ));
    let mut shot = plume.coupled(&world, &links, 1.2).unwrap();
    assert!(matches!(
        shot.seek(Duration::from_millis(25)),
        Err(CouplingError::Motion)
    ));
    assert_eq!(shot.gas().seconds(), 0.);
    assert_eq!(shot.rigid().bodies()[0].position, Vec3::ZERO);
    plume.ticks_per_second = 20;
    assert!(matches!(
        plume.coupled(&world, &links, 1.),
        Err(CouplingError::Clock)
    ));
}

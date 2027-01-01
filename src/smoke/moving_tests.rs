use super::*;
use glam::{Quat, vec3};

fn chamber() -> Plume {
    Plume {
        min: vec3(-0.675, -0.6, -0.525),
        cells: [18, 16, 14],
        cell_size: 0.075,
        sources: Vec::new(),
        ticks_per_second: 20,
        pressure_iterations: 38,
        wind: Vec3::ZERO,
        vorticity: 0.,
        drag: 0.,
        buoyancy: 0.,
        dissipation: 0.,
        ..Default::default()
    }
}

fn piston() -> MovingBody {
    let initial = Kinematics {
        position: -0.22 * Vec3::X,
        velocity: 1.6 * Vec3::X,
        ..Default::default()
    };
    MovingBody::solid(
        Sdf::rounded_box(Vec3::ZERO, vec3(0.08, 0.8, 0.7), 0.).unwrap(),
        1.1,
        move |t| initial.advance(t),
    )
}

#[test]
fn sampled_nonuniform_motion_recovers_world_twist_across_quaternion_signs() {
    let motion = Kinematics::from_path(0.5, |seconds| {
        let t = seconds as f32;
        let q = Quat::from_rotation_y(2. * t * t) * Quat::from_rotation_x(0.77);
        (vec3(t * t, t, 0.), if t > 0.5 { -q } else { q })
    });
    assert!(motion.velocity.abs_diff_eq(vec3(1., 1., 0.), 0.0001));
    assert!(motion.angular_velocity.abs_diff_eq(2. * Vec3::Y, 0.0001));
    let first = Kinematics::from_path(0., |t| (Vec3::X * t as f32, Quat::IDENTITY));
    assert_eq!(first.velocity, Vec3::X);
    assert_eq!(first.angular_velocity, Vec3::ZERO);
}

#[test]
fn a_piston_accelerates_air_and_pressure_removes_divergence() {
    let config = chamber();
    let bodies = [piston()];
    let mut shot = config.solver_with_motion(&bodies).unwrap();
    assert!(shot.pressure_stats().is_none());
    shot.seek(Duration::from_millis(50)).unwrap();
    let stats = shot.pressure_stats().unwrap();
    let air = shot.sample(vec3(0.12, 0., 0.));
    eprintln!("piston {stats:?}, air {:.5} m/s", air.velocity.x);
    assert_eq!(stats.substeps, 3);
    assert!(stats.solid_cells >= 2 * 14 * 16);
    assert!(stats.divergence_before > 0.001);
    assert!(stats.divergence_after < stats.divergence_before * 0.01);
    assert!(air.velocity.x > 0.4);
    assert_eq!(air.density, 0.);
}

#[test]
fn translating_and_rotating_faces_match_analytic_rigid_velocity_in_wind() {
    let config = Plume {
        wind: vec3(0.48, -0.73, 0.35),
        ..chamber()
    };
    let initial = Kinematics {
        velocity: vec3(0.12, -0.08, 0.03),
        angular_velocity: 3.6 * Vec3::Z,
        ..Default::default()
    };
    let bodies = [MovingBody::solid(
        Sdf::rounded_box(Vec3::ZERO, vec3(0.31, 0.09, 0.11), 0.02).unwrap(),
        0.36,
        move |t| initial.advance(t),
    )];
    let mut solver = config.solver_with_motion(&bodies).unwrap();
    solver.seek(Duration::from_millis(200)).unwrap();
    let pose = initial.advance(0.2);
    let mut faces = 0;
    let mut worst = 0f32;
    solver.grid.each(|i, p| {
        for (k, s) in solver.grid.strides.into_iter().enumerate() {
            if solver.walls.solid[i] == solver.walls.solid[i + s] {
                continue;
            }
            let face = solver.grid.world(p + 0.5 * Vec3::AXES[k]);
            let actual = solver.velocity[i][k] + config.wind[k];
            let expected = pose.velocity_at(face)[k];
            worst = worst.max((actual - expected).abs());
            faces += 1;
        }
    });
    eprintln!("{faces} rotating faces, max normal speed error {worst:e}");
    assert!(faces > 60 && worst < 2e-6);
    let point = pose.position + pose.rotation * Vec3::X * 0.21;
    assert!(
        solver
            .sample(point)
            .velocity
            .abs_diff_eq(pose.velocity_at(point), 2e-6)
    );
    assert_eq!(solver.sample(point).oxidizer, 0.);
}

#[test]
fn a_swept_divider_displaces_smoke_without_carrying_fuel_across_it() {
    let plume = chamber();
    let bodies = [piston()];
    let mut s = plume.solver_with_motion(&bodies).unwrap();
    s.grid.each(|i, p| {
        let x = s.grid.world(p).x;
        if x > 0. && x < 0.2 {
            s.medium[i] = Vec4::new(1., 0., 0.7, 0.2);
        }
    });
    s.seek(Duration::from_millis(250)).unwrap();
    let center = bodies[0].pose(s.seconds()).position;
    let mut front = 0.;
    let mut mass = 0.;
    let mut moment = 0.;
    s.grid.each(|i, p| {
        let x = s.grid.world(p).x;
        assert!(s.medium[i].x <= 1.00001 && s.medium[i].z <= 0.70001);
        if x < center.x || s.walls.solid[i] {
            assert_eq!(s.medium[i], Vec4::ZERO, "residue at {p}");
        } else {
            mass += s.medium[i].x;
            moment += x * s.medium[i].x;
            front += s.medium[i].z;
        }
    });
    eprintln!("displaced smoke centroid x = {} m", moment / mass);
    assert!(front > 1. && moment / mass > 0.3);
}

#[test]
fn local_outlets_inherit_translation_rotation_and_angular_velocity() {
    let plume = chamber();
    let point = vec3(0.1125, 0.0375, 0.0375);
    let pose = Kinematics {
        position: point - 0.15 * Vec3::Y,
        rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        velocity: 0.5 * Vec3::X,
        angular_velocity: 2. * Vec3::Z,
    };
    let source = Source {
        center: 0.15 * Vec3::X,
        velocity: 1.4 * Vec3::X,
        radius: 0.13,
        turbulence: 0.,
        density: 0.,
        heat: 1.,
        fuel: 1.,
        start: Duration::from_millis(5),
        duration: Some(Duration::from_millis(10)),
        ..Default::default()
    };
    let bodies = [MovingBody::emitter(source, move |t| pose.advance(t))];
    let mut solver = plume.solver_with_motion(&bodies).unwrap();
    solver.inject(0., 0.025);
    let z = solver.grid.local(point).round().as_uvec3();
    let i = z.x as usize
        + solver.grid.strides[1] * z.y as usize
        + solver.grid.strides[2] * z.z as usize;
    let mix = 1. - (-0.32f32).exp();
    assert!(solver.velocity[i].abs_diff_eq(mix * vec3(0.2, 1.4, 0.), 1e-6));
    assert!((solver.medium[i].z - mix).abs() < 1e-6);
    assert_eq!(solver.sample(Vec3::NEG_X * 0.35).fuel, 0.);
    solver.reset().unwrap();
    solver.seek(Duration::from_millis(50)).unwrap();
    assert!(solver.sample(point).reaction_rate > 0.);
}

#[test]
fn moving_flame_replays_after_crossing_fixed_obstacles() {
    let mut plume = chamber();
    plume
        .obstacles
        .push(Sdf::sphere(Vec3::ZERO, 0.105).unwrap());
    let mut body = MovingBody::solid(Sdf::sphere(Vec3::ZERO, 0.135).unwrap(), 0.135, |t| {
        Kinematics {
            position: -0.33 * Vec3::X,
            velocity: 1.1 * Vec3::X,
            angular_velocity: Vec3::Z,
            ..Default::default()
        }
        .advance(t)
    });
    body.sources.push(Source {
        center: 0.19 * Vec3::Y,
        fuel: 1.,
        ..Default::default()
    });
    let bodies = [body];
    let mut solver = plume.solver_with_motion(&bodies).unwrap();
    let time = Duration::from_millis(300);
    solver.seek(time).unwrap();
    assert_eq!(solver.obstacle_velocity(Vec3::ZERO), Some(Vec3::ZERO));
    let flame = solver.reaction.clone();
    let fields = solver.medium.clone();
    let flow = solver.velocity.clone();
    let stats = solver.pressure_stats();
    assert!(flame.iter().any(|v| *v > 0.1));
    solver.seek(Duration::from_millis(550)).unwrap();
    solver.seek(Duration::from_millis(50)).unwrap();
    solver.seek(time).unwrap();
    assert_eq!(solver.reaction, flame);
    assert_eq!(solver.medium, fields);
    assert_eq!(solver.velocity, flow);
    assert_eq!(solver.pressure_stats(), stats);
}

#[test]
fn bad_pose_or_excess_motion_is_reported_and_resets_the_clock() {
    let plume = chamber();
    let bodies = [MovingBody::emitter(Source::default(), |t| Kinematics {
        velocity: if t > 0.06 { Vec3::NAN } else { Vec3::ZERO },
        ..Default::default()
    })];
    let mut shot = plume.solver_with_motion(&bodies).unwrap();
    assert!(matches!(
        shot.seek(Duration::from_millis(100)),
        Err(SmokeError::Settings)
    ));
    assert_eq!(shot.seconds(), 0.);
    assert!(shot.medium.iter().all(|m| *m == Vec4::ZERO));
    let bodies = [MovingBody::emitter(Source::default(), |t| {
        Kinematics {
            velocity: Vec3::X * 400.,
            ..Default::default()
        }
        .advance(t)
    })];
    let mut shot = plume.solver_with_motion(&bodies).unwrap();
    assert!(matches!(
        shot.seek(Duration::from_millis(50)),
        Err(SmokeError::Diverged)
    ));
    assert_eq!(shot.seconds(), 0.);
}

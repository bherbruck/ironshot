use super::*;
use std::collections::HashMap;

fn drop_at(position: Vec3) -> Particle {
    Particle {
        position,
        velocity: Vec3::ZERO,
    }
}

#[test]
fn local_hash_finds_each_pair_once_including_negative_cells() {
    let particles: Vec<_> = (0..128)
        .map(|i| {
            drop_at(Vec3::new(
                ((i * 5) % 13) as f32 * 0.23 - 2.0,
                ((i * 11) % 17) as f32 * 0.14 - 1.0,
                ((i * 7) % 19) as f32 * 0.16 - 1.0,
            ))
        })
        .collect();
    let mut neighbors = Neighbors::default();
    let mut expected = Vec::new();
    for (i, a) in particles.iter().enumerate() {
        for (j, b) in particles.iter().enumerate().skip(i + 1) {
            if a.position.distance_squared(b.position) < 0.25 {
                expected.push([i, j]);
            }
        }
    }
    neighbors.build(&particles, 0.5).unwrap();
    neighbors.pairs.sort_unstable();
    assert_eq!(neighbors.pairs, expected);
    let overlapping = vec![drop_at(Vec3::ZERO); 300];
    assert!(matches!(
        neighbors.build(&overlapping, 0.5),
        Err(FluidError::Crowded)
    ));
}

#[test]
fn seeking_across_a_finite_pour_has_no_history() {
    let mut world = Liquid::default();
    world.emitters.push(Emitter {
        start: Duration::from_millis(100),
        duration: Duration::from_millis(200),
        rate: 360,
        ..Default::default()
    });
    let mut solver = world.solver().unwrap();
    assert!(solver.mesh(0.006).unwrap().is_none());
    solver.seek(Duration::from_millis(250)).unwrap();
    let before = solver.particles().to_vec();
    assert_eq!(before.len(), 54);
    solver.seek(Duration::from_millis(500)).unwrap();
    assert_eq!(solver.particles().len(), 72);
    solver.seek(Duration::from_millis(125)).unwrap();
    solver.seek(Duration::from_millis(250)).unwrap();
    assert_eq!(solver.particles(), before);
}

#[test]
fn neighboring_drops_separate_without_moving_their_center_of_mass() {
    let mut world = Liquid {
        gravity: Vec3::ZERO,
        ..Liquid::default()
    };
    let center = Vec3::Y * 0.15;
    world.particles = vec![drop_at(center), drop_at(center)];
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(5)).unwrap();
    let (a, b) = (
        solver.particles()[0].position,
        solver.particles()[1].position,
    );
    assert!(((a + b) * 0.5).abs_diff_eq(center, 1e-6));
    assert!((a.distance(b) - world.spacing).abs() < 1e-6);
}

#[test]
fn signed_distance_obstacle_and_tank_exclude_markers() {
    let mut world = Liquid::default();
    let obstacle = Sdf::sphere(Vec3::Y * 0.1, 0.06).unwrap();
    world.obstacles.push(obstacle.clone());
    world.particles.push(drop_at(Vec3::Y * 0.22));
    world.particles.push(drop_at(Vec3::new(0.11, 0.22, 0.0)));
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(400)).unwrap();
    assert!((obstacle.distance(solver.particles()[0].position) - 0.006).abs() < 1e-5);
    assert_eq!(solver.particles()[1].position.y, 0.006);
}

#[test]
fn reconstructed_surface_is_closed_smooth_and_reproducible() {
    let mut world = Liquid::default();
    world.emitters.push(Emitter::default());
    let mut solver = world.solver().unwrap();
    solver.seek(Duration::from_millis(300)).unwrap();
    let mesh = solver.mesh(0.006).unwrap().unwrap();
    let repeat = solver.mesh(0.006).unwrap().unwrap();
    assert_eq!(mesh.positions(), repeat.positions());
    assert_eq!(mesh.indices(), repeat.indices());
    assert!(mesh.normals().unwrap().iter().all(|n| n.is_normalized()));
    let mut edges = HashMap::new();
    for &[a, b, c] in mesh.indices() {
        for (v, w) in [(a, b), (b, c), (c, a)] {
            *edges.entry((v.min(w), v.max(w))).or_insert(0) += 1;
        }
    }
    assert!(!edges.is_empty() && edges.values().all(|&count| count == 2));
}

#[test]
fn emission_budget_is_checked_before_advancing() {
    let world = Liquid {
        emitters: vec![Emitter::default()],
        max_particles: 10,
        ..Liquid::default()
    };
    let mut solver = world.solver().unwrap();
    assert!(matches!(
        solver.seek(Duration::from_secs(2)),
        Err(FluidError::Budget)
    ));
    assert!(solver.particles().is_empty());
    assert!(matches!(solver.mesh(0.0), Err(FluidError::Voxel)));
}

#[test]
#[ignore = "manual release timing"]
fn pour_timings() {
    use std::time::Instant;
    let mut world = Liquid::default();
    world.emitters.push(Emitter::default());
    let mut solver = world.solver().unwrap();
    let mut time = Duration::ZERO;
    let mut surfaces = Vec::new();
    for frame in 1..=60 {
        let start = Instant::now();
        solver
            .seek(Duration::from_secs_f64(frame as f64 / 60.0))
            .unwrap();
        time += start.elapsed();
        if frame % 6 == 0 {
            let start = Instant::now();
            let mesh = solver.mesh(world.spacing * 0.5).unwrap().unwrap();
            surfaces.push(start.elapsed());
            eprintln!(
                "{}ms, {} particles -> {} triangles in {:?}",
                frame * 1000 / 60,
                solver.particles().len(),
                mesh.indices().len(),
                surfaces.last().unwrap()
            );
        }
    }
    surfaces.sort();
    eprintln!(
        "60 unmeshed seeks in {time:?}, median of 10 meshes {:?}",
        (surfaces[4] + surfaces[5]) / 2
    );
}

#[test]
fn exact_tick_emission_matches_fractional_frame_times() {
    let world = Liquid {
        emitters: vec![Emitter {
            rate: 240,
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut solver = world.solver().unwrap();
    for frame in 1..=30 {
        solver
            .seek(Duration::from_nanos(frame * 1_000_000_000 / 60))
            .unwrap();
        assert_eq!(solver.particles().len(), 4 * frame as usize);
    }
}

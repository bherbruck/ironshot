use super::*;
use crate::{Camera, Frame, Lighting};

fn compact() -> Plume {
    Plume {
        min: Vec3::new(-0.5, 0.0, -0.5),
        cells: [10, 16, 10],
        cell_size: 0.1,
        pressure_iterations: 10,
        ticks_per_second: 24,
        sources: vec![Source {
            center: Vec3::Y * 0.32,
            radius: 0.26,
            duration: Some(Duration::from_millis(250)),
            ..Source::default()
        }],
        ..Plume::default()
    }
}

#[test]
fn pressure_reduces_divergence() {
    let p = compact();
    let mut solver = p.solver().unwrap();
    solver.grid.each(|i, position| {
        solver.velocity[i] = (position - Vec3::new(5.5, 6., 5.5)).normalize_or_zero();
    });
    let error = |s: &mut Solver| {
        s.compute_divergence();
        let mut sum = 0.0;
        s.grid.each(|i, _| sum += s.divergence[i].powi(2));
        sum
    };
    let initial = error(&mut solver);
    solver.project();
    assert!(error(&mut solver) < initial * 0.5);
}

#[test]
fn cooling_rise_and_seek_are_deterministic() {
    let mut p = compact();
    p.sources[0].velocity = Vec3::ZERO;
    p.sources[0].turbulence = 0.0;
    let mut solver = p.solver().unwrap();
    let metrics = |s: &Solver| {
        let mut mass = 0.0;
        let mut weighted = 0.0;
        let mut peak = 0.0_f32;
        s.grid.each(|i, pos| {
            mass += s.medium[i].x;
            weighted += s.medium[i].x * pos.y;
            peak = peak.max(s.medium[i].y);
        });
        (weighted / mass, peak)
    };
    solver.seek(Duration::from_millis(250)).unwrap();
    let start = metrics(&solver);
    let initial = solver.medium.clone();
    solver.seek(Duration::from_millis(750)).unwrap();
    let later = metrics(&solver);
    assert!(later.0 > start.0 && later.1 < start.1);
    let end = solver.velocity.clone();
    solver.seek(Duration::from_millis(250)).unwrap();
    assert_eq!(solver.medium, initial);
    solver.seek(Duration::from_millis(750)).unwrap();
    assert_eq!(solver.velocity, end);
    solver.seek(Duration::ZERO).unwrap();
    assert!(solver.medium.iter().all(|&m| m == Vec4::ZERO));
}

fn camera() -> Camera {
    Camera {
        eye: Vec3::new(0., 0.8, 2.0),
        target: Vec3::new(0., 0.8, 0.),
        near: 0.1,
        far: 5.0,
        ..Camera::default()
    }
}

#[test]
fn rays_stop_at_opaque_depth_and_keep_geometry_keys() {
    let p = compact();
    let mut solver = p.solver().unwrap();
    solver.medium.fill(Vec4::X);
    let volume = Volume {
        extinction: 2.,
        albedo: Vec3::ZERO,
        emission: 0.,
        samples_per_cell: 2,
    };
    for view in [camera(), camera().orthographic()] {
        for (z, path) in [(1.0, 0.0_f32), (0., 0.5), (-1.0, 1.0)] {
            let mut frame = Frame::new(1, 1).unwrap();
            frame.enable_linear();
            frame.rgba.fill(255);
            frame.linear[0] = Vec3::ONE;
            frame.ids[0] = 33;
            frame.faces[0] = 77;
            let depth = view
                .view_projection(1.0)
                .project_point3(Vec3::new(0., 0.8, z))
                .z;
            frame.depth[0] = depth;
            solver
                .composite(&mut frame, &view, &Lighting::default(), volume)
                .unwrap();
            let hit = frame.pick(0, 0).unwrap();
            assert_eq!(
                (hit.id, hit.face, hit.depth, hit.rgba[3]),
                (33, 77, depth, 255)
            );
            assert!(frame.linear[0].abs_diff_eq(Vec3::splat((-2. * path).exp()), 2e-5));
        }
    }
}

#[test]
fn transparent_plates_receive_straight_alpha_and_hdr_fire() {
    let p = compact();
    let mut solver = p.solver().unwrap();
    solver.medium.fill(Vec4::new(1.0, 1.0, 0.0, 0.0));
    let mut frame = Frame::new(3, 3).unwrap();
    let volume = Volume {
        extinction: 1.0,
        albedo: Vec3::ZERO,
        ..Volume::default()
    };
    let light = Lighting::default();
    assert!(matches!(
        solver.composite(&mut frame, &camera(), &light, volume),
        Err(SmokeError::MissingLinear)
    ));
    frame.enable_linear();
    solver
        .composite(&mut frame, &camera(), &light, volume)
        .unwrap();
    assert_eq!(frame.rgba[4 * 4 + 3], 161);
    assert!((frame.linear[4].x - volume.emission).abs() < 1e-4);
    assert!(frame.linear[4].x > frame.linear[4].y);
    assert!(frame.pick(1, 1).is_none());
}

#[test]
fn invalid_domain_and_invalid_source_are_rejected() {
    let mut p = compact();
    p.cells = [u32::MAX; 3];
    assert!(matches!(p.solver(), Err(SmokeError::Grid)));
    let mut p = compact();
    p.sources[0].heat = f32::NAN;
    assert!(matches!(p.solver(), Err(SmokeError::Settings)));
}

#[test]
fn blocked_faces_stop_transport_even_when_wind_crosses_multiple_cells_per_tick() {
    let mut plume = compact();
    plume.wind = Vec3::Y * 8.0;
    plume.sources[0].duration = None;
    plume.sources[0].fuel = 1.0;
    plume.sources[0].premix = 0.2;
    let mut free = plume.solver().unwrap();
    let t = Duration::from_millis(350);
    free.seek(t).unwrap();
    assert!(free.sample(Vec3::Y * 1.15).density > 0.001);

    // One occupied row across the entire tank.
    plume
        .obstacles
        .push(Sdf::rounded_box(Vec3::Y * 0.75, Vec3::new(1., 0.046, 1.), 0.).unwrap());
    let mut blocked = plume.solver().unwrap();
    blocked.seek(t).unwrap();
    let stride = blocked.grid.strides[1];
    blocked.grid.each(|i, p| {
        if p.y >= 8.0 {
            assert_eq!(blocked.medium[i], Vec4::ZERO, "leak at {p}");
            assert_eq!(blocked.reaction[i], 0.);
        }
        if p.y == 8.0 {
            assert_eq!(blocked.velocity[i].y + plume.wind.y, 0.);
            assert_eq!(blocked.velocity[i - stride].y + plume.wind.y, 0.);
        }
    });
    assert!(blocked.sample(Vec3::Y * 0.35).density > 0.);
    assert_eq!(blocked.sample(Vec3::Y * 0.75).oxidizer, 0.);
}

#[test]
fn a_partial_baffle_redirects_flow_around_its_edges() {
    let mut p = compact();
    p.wind = Vec3::Y * 2.0;
    p.sources[0].duration = None;
    p.sources[0].velocity = Vec3::Y;
    p.sources[0].turbulence = 0.;
    p.sources[0].radius = 0.31;
    p.obstacles.push(Sdf::sphere(Vec3::Y * 0.72, 0.16).unwrap());
    let mut solver = p.solver().unwrap();
    solver.seek(Duration::from_millis(600)).unwrap();
    let mut side = 0.0_f32;
    let mut above = 0.0_f32;
    solver.grid.each(|i, pos| {
        if solver.walls.solid[i] {
            assert_eq!(solver.medium[i], Vec4::ZERO);
        }
        if pos.y == 8.0 && !solver.walls.solid[i] {
            side = side.max(solver.medium[i].x * solver.velocity[i].x.abs());
        }
        if pos.y >= 11.0 {
            above = above.max(solver.medium[i].x);
        }
    });
    assert!(
        side > 1e-4 && above > 1e-4,
        "side flux {side}, smoke above {above}"
    );
}

#[test]
fn reaction_consumes_only_the_available_reactants() {
    let reaction = Combustion {
        oxidizer_per_fuel: 2.0,
        heat_release: 3.0,
        soot_yield: 0.4,
        ..Default::default()
    };
    let mut cell = Vec4::new(0., 0.1, 1., 0.5);
    assert_eq!(reaction.react(&mut cell, 1.), 0.0);
    cell.y = 1.0;
    let burned = reaction.react(&mut cell, 1.);
    assert_eq!(burned, 0.25);
    assert!(cell.abs_diff_eq(Vec4::new(0.1, 1.75, 0.75, 1.), 1e-6));
    assert_eq!(reaction.react(&mut cell, 1.), 0.0);
}

#[test]
fn a_flame_needs_oxidizer_and_replays_identically() {
    let mut p = compact();
    p.sources[0].fuel = 1.0;
    p.sources[0].density = 0.;
    p.sources[0].heat = 0.65;
    p.sources[0].premix = 0.;
    p.sources[0].turbulence = 0.;
    let t = Duration::from_millis(125);
    let mut flame = p.solver().unwrap();
    flame.seek(t).unwrap();
    let sample = flame.sample(p.sources[0].center);
    assert!(sample.reaction_rate > 0. && sample.density > 0.);
    assert!(sample.oxidizer < p.combustion.ambient_oxidizer);
    let state = flame.medium.clone();
    flame.seek(Duration::from_millis(500)).unwrap();
    flame.seek(t).unwrap();
    assert_eq!(flame.medium, state);
    assert_eq!(flame.sample(p.sources[0].center), sample);

    p.combustion.ambient_oxidizer = 0.;
    let mut starved = p.solver().unwrap();
    starved.seek(t).unwrap();
    let cold = starved.sample(p.sources[0].center);
    assert!(cold.fuel > sample.fuel && cold.heat < sample.heat);
    assert_eq!(cold.density, 0.);
    assert_eq!(cold.reaction_rate, 0.);
}

#[test]
fn invalid_reaction_and_nonfinite_distances_are_rejected() {
    let mut p = compact();
    p.combustion.oxidizer_per_fuel = 0.;
    assert!(matches!(p.solver(), Err(SmokeError::Settings)));
    p.combustion = Combustion::default();
    p.obstacles.push(Sdf::new(|_| f32::NAN));
    assert!(matches!(p.solver(), Err(SmokeError::Settings)));
}

#[test]
fn solid_interpolation_does_not_feed_a_starved_flame() {
    let mut p = compact();
    p.obstacles
        .push(Sdf::rounded_box(Vec3::Y * 0.75, Vec3::new(1., 0.046, 1.), 0.).unwrap());
    let mut s = p.solver().unwrap();
    s.grid.each(|i, _| {
        if !s.walls.solid[i] {
            s.medium[i] = Vec4::ONE;
        }
    });
    let sample = s.sample(Vec3::Y * 0.69);
    assert!(sample.oxidizer < 1e-5);
    assert!((sample.fuel - 1.0).abs() < 1e-5);
}

#[test]
fn clean_fuel_reaction_is_visible_even_without_soot() {
    let mut p = compact();
    p.sources[0].fuel = 1.;
    p.sources[0].density = 0.;
    p.combustion.soot_yield = 0.;
    let mut solver = p.solver().unwrap();
    solver.seek(Duration::from_millis(125)).unwrap();
    let light = Lighting::default();
    let mut frame = Frame::new(7, 7).unwrap();
    frame.enable_linear();
    let camera = Camera {
        eye: p.sources[0].center + 2. * Vec3::Z,
        target: p.sources[0].center,
        ..camera()
    };
    solver
        .composite(&mut frame, &camera, &light, Volume::default())
        .unwrap();
    let center = frame.linear[24];
    assert!(center.z > center.x && center.z > 0.0);
    assert!(frame.rgba[24 * 4 + 3] > 0);
}

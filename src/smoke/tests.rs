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
    assert!(solver.medium.iter().all(|&m| m == Vec2::ZERO));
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
    solver.medium.fill(Vec2::new(1.0, 0.0));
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
    solver.medium.fill(Vec2::ONE);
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

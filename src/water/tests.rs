use super::*;
use glam::vec3;

fn tray() -> ShallowWater {
    ShallowWater {
        cells: [24, 16],
        origin: vec2(-0.12, -0.08),
        ..Default::default()
    }
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() <= b.abs() * 2e-5 + 1e-12, "{a} vs {b}");
}

#[test]
fn level_lake_stays_at_rest_over_steps_and_a_dry_bank() {
    let spec = ShallowWater {
        bed: (0..384)
            .map(|i| {
                if i % 24 > 19 {
                    0.06
                } else {
                    0.0019 * (i % 24) as f32
                }
            })
            .collect(),
        ..tray()
    };
    let mut solver = spec.solver().unwrap();
    let volume = solver.volume();
    solver.seek(Duration::from_secs(1)).unwrap();
    near(solver.volume(), volume);
    for (i, &cell) in solver.cells().iter().enumerate() {
        assert!(cell.velocity().length() < 1e-5);
        assert!((cell.depth - (spec.level - spec.bed[i]).max(0.)).abs() < 1e-6);
    }
    let surface = solver.surface_mesh(0.00001).unwrap().unwrap();
    assert!(surface.bounds().1.x < spec.high().x - 0.025);
    assert!(surface.normals().unwrap().iter().all(|n| n.y > 0.99));
}

#[test]
fn clipping_meets_the_bank_without_degenerate_triangles() {
    let water = ShallowWater {
        cells: [3, 2],
        origin: Vec2::ZERO,
        spacing: 1.,
        level: 0.5,
        bed: vec![0., 0., 1., 0., 0., 1.],
        ..tray()
    };
    let mesh = water.solver().unwrap().surface_mesh(0.).unwrap().unwrap();
    assert_eq!(mesh.bounds().1.x, 2.);
    assert_eq!(mesh.bounds().1.y, 0.5);
    let dry = ShallowWater {
        depth: vec![0.5, 0.5, 0., 0.5, 0., 0.],
        bed: vec![],
        ..water
    };
    let mesh = dry.solver().unwrap().surface_mesh(0.).unwrap().unwrap();
    for tri in mesh.indices() {
        let [a, b, c] = tri.map(|i| mesh.positions()[i as usize]);
        assert!((b - a).cross(c - a).y > 0.);
    }
}

#[test]
fn dam_break_floods_dry_cells_and_cannot_cross_a_raised_wall() {
    let spec = ShallowWater {
        bed: (0..384)
            .map(|i| if i % 24 == 18 { 1. } else { 0. })
            .collect(),
        depth: (0..384)
            .map(|i| if i % 24 < 9 { 0.055 } else { 0. })
            .collect(),
        ..tray()
    };
    let mut solver = spec.solver().unwrap();
    let volume = solver.volume();
    solver.seek(Duration::from_millis(110)).unwrap();
    near(solver.volume(), volume);
    assert!(solver.cells()[13].depth > 0.003);
    for (i, c) in solver.cells().iter().enumerate() {
        assert!(c.depth >= 0. && c.finite());
        if i % 24 >= 18 {
            assert_eq!(c.depth, 0.)
        }
    }
}

#[test]
fn seeded_splash_conserves_volume_and_deposits_each_parcel_once() {
    let impact = Impact {
        center: tray().origin,
        velocity: vec3(1.5, -3.1, 0.5),
        ..Default::default()
    };
    let water = ShallowWater {
        level: 0.,
        impacts: vec![impact],
        ..tray()
    };
    let mut state = water.solver().unwrap();
    let volume = f64::from(impact.volume);
    near(state.volume(), volume);
    assert_eq!(state.drops().len(), 48);
    assert!(state.spray_mesh().unwrap().is_some());
    state.seek(Duration::from_millis(50)).unwrap();
    near(state.volume(), volume);
    assert!(state.drops().iter().any(|p| p.position.y > 0.03));
    state.seek(Duration::from_secs(1)).unwrap();
    assert!(state.drops().is_empty() && state.spray_mesh().unwrap().is_none());
    near(state.volume(), volume);
}

#[test]
fn unsorted_timeline_is_inclusive_and_seek_replays_bit_exactly() {
    let spec = ShallowWater {
        impacts: vec![
            Impact {
                at: Duration::from_millis(35),
                seed: 73,
                ..Default::default()
            },
            Impact {
                at: Duration::from_millis(25),
                seed: 9,
                ..Default::default()
            },
        ],
        ..tray()
    };
    let mut a = spec.solver().unwrap();
    let mut b = spec.solver().unwrap();
    let initial = a.volume();
    a.seek(Duration::from_millis(24)).unwrap();
    assert!(a.drops().is_empty());
    a.seek(Duration::from_millis(25)).unwrap();
    near(a.volume(), initial + 0.00018);
    let shot = Duration::from_millis(92);
    b.seek(shot).unwrap();
    a.seek(Duration::from_millis(480)).unwrap();
    a.seek(shot).unwrap();
    assert_eq!(a.tick(), 11);
    assert_eq!(a.cells(), b.cells());
    assert_eq!(a.drops(), b.drops());
    assert!(!a.drops().is_empty());
    assert_eq!(
        a.foam_map().unwrap().texture.rgba(),
        b.foam_map().unwrap().texture.rgba()
    );
}

fn coating() -> ShallowWater {
    ShallowWater {
        level: 0.,
        film: WetFilm {
            retention: 0.001,
            capacity: 0.001,
            absorption: 4.,
            diffusivity: 0.0002,
            drift: vec2(0., 0.12),
            evaporation: 0.,
        },
        impacts: vec![Impact {
            center: vec2(0., -0.04),
            volume: 0.0000003,
            radius: 0.019,
            velocity: Vec3::ZERO,
            spray: 0.,
            droplets: 0,
            ..Default::default()
        }],
        ..tray()
    }
}

#[test]
fn wet_film_drains_downhill_wicks_sideways_and_evaporates() {
    let spec = coating();
    let mut solver = spec.solver().unwrap();
    assert!(solver.surface_mesh(0.).unwrap().is_none());
    let centroid = |solver: &Solver| {
        let sum = solver.cells().iter().map(|c| c.film).sum::<f32>();
        solver
            .cells()
            .iter()
            .enumerate()
            .map(|(i, c)| spec.point(i).y * c.film)
            .sum::<f32>()
            / sum
    };
    let volume = solver.volume();
    let start = centroid(&solver);
    solver.seek(Duration::from_millis(250)).unwrap();
    near(solver.volume(), volume);
    assert!(centroid(&solver) > start + 0.02);
    assert!(solver.cells()[4 * 24 + 8].absorbed > 0.);
    let bed = solver.bed_mesh().unwrap();
    let map = solver.wetness_map().unwrap();
    assert_eq!(map.texture.width(), 24);
    assert!(
        bed.uvs()
            .unwrap()
            .iter()
            .any(|&uv| map.sample_data(uv).x > 0.01)
    );
    let dry = ShallowWater {
        film: WetFilm {
            evaporation: 0.001,
            ..spec.film
        },
        ..spec
    };
    let mut solver = dry.solver().unwrap();
    solver.seek(Duration::from_secs(1)).unwrap();
    assert!(solver.volume() < 1e-11);
}

#[test]
fn invalid_dimensions_footprints_and_step_budgets_fail_cleanly() {
    assert!(
        ShallowWater {
            cells: [0, 1],
            ..tray()
        }
        .solver()
        .is_err()
    );
    assert!(
        ShallowWater {
            bed: vec![1.],
            ..tray()
        }
        .solver()
        .is_err()
    );
    assert!(
        ShallowWater {
            impacts: vec![Impact {
                droplets: 0,
                ..Default::default()
            }],
            ..tray()
        }
        .solver()
        .is_err()
    );
    let bad = ShallowWater {
        film: WetFilm {
            diffusivity: 100.,
            ..Default::default()
        },
        ..tray()
    };
    let mut solver = bad.solver().unwrap();
    assert!(matches!(
        solver.seek(Duration::from_millis(20)),
        Err(WaterError::Step)
    ));
    assert_eq!(solver.tick(), 0);
    assert!(solver.surface_mesh(f32::NAN).is_err());
}

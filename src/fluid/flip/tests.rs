use super::*;
use crate::{Mesh, geometry::sdf::Sdf};
use glam::vec3;
use std::time::Duration;

fn cube(side: usize, center: Vec3, spacing: f32, velocity: impl Fn(Vec3) -> Vec3) -> Vec<Particle> {
    (0..side.pow(3))
        .map(|i| {
            let a = vec3(
                (i % side) as f32,
                (i / side % side) as f32,
                (i / (side * side)) as f32,
            );
            let delta = (a - 0.5 * (side - 1) as f32) * spacing;
            Particle {
                position: center + delta,
                velocity: velocity(delta),
            }
        })
        .collect()
}

fn enclosure() -> Liquid {
    Liquid {
        min: Vec3::ZERO,
        max: Vec3::splat(0.25),
        spacing: 1. / 64.,
        gravity: Vec3::ZERO,
        viscosity: 0.,
        cohesion: 0.,
        ..Default::default()
    }
}

fn volume(mesh: &Mesh) -> f64 {
    mesh.indices()
        .iter()
        .map(|&face| {
            let [a, b, c] = face.map(|i| mesh.positions()[i as usize].as_dvec3());
            a.dot(b.cross(c)) / 6.
        })
        .sum::<f64>()
        .abs()
}

#[test]
fn free_surface_pressure_reduces_compressive_divergence() {
    let mut liquid = enclosure();
    liquid.particles = cube(10, Vec3::splat(0.125), liquid.spacing, |p| -6. * p);
    let mut shot = liquid.flip_solver(Flip::default()).unwrap();
    assert_eq!(shot.projection(), None);
    shot.seek(Duration::from_millis(5)).unwrap();
    let stats = shot.projection().unwrap();
    eprintln!("free surface: {stats:?}");
    assert!(stats.divergence_before > 5.);
    assert!(stats.divergence_after < stats.divergence_before * 2e-5);
    assert!(stats.wet_cells > 100 && stats.iterations > 1);
    assert!(stats.occupied_volume >= shot.marker_volume());
}

#[test]
fn closed_tank_with_disconnected_chambers_blocks_all_normal_flux() {
    let mut liquid = enclosure();
    // A wall crossing the grid faces but neither neighbouring cell centre.
    liquid
        .obstacles
        .push(Sdf::new(|p| (p.x - 0.125).abs() - 0.001));
    let particles = cube(8, Vec3::splat(0.125), 1. / 32., |p| {
        vec3(0.42, p.x * 2., p.y * 4.)
    });
    let mut grid = Grid::new(&liquid, Flip::default()).unwrap();
    grid.scatter(&particles);
    grid.project().unwrap();
    let stats = grid.stats.unwrap();
    eprintln!("closed tank: {stats:?}");
    assert_eq!(stats.wet_cells, 512);
    assert!(stats.divergence_after < stats.divergence_before * 2e-5);
    let mut inner = 0;
    for &i in &grid.wet {
        let node = &grid.nodes[i];
        for (k, &d) in grid.stride.iter().enumerate() {
            for j in [i, i + d] {
                if grid.nodes[j].blocked[k] {
                    assert_eq!(grid.nodes[j].velocity[k], 0.);
                }
            }
        }
        if node.blocked[0] && grid.nodes[i - 1].row != 0 {
            inner += 1;
        }
    }
    assert_eq!(inner, 64);
}

#[test]
fn uniform_translation_preserves_marker_and_reconstructed_volumes() {
    let mut liquid = enclosure();
    let velocity = vec3(0.125, 0.0625, 0.);
    liquid.particles = cube(7, Vec3::splat(0.125), liquid.spacing, |_| velocity);
    let voxel = liquid.spacing * 0.5;
    let mut shot = liquid.flip_solver(Flip::default()).unwrap();
    let initial = volume(&shot.mesh(voxel).unwrap().unwrap());
    let marker = shot.marker_volume();
    shot.seek(Duration::from_millis(200)).unwrap();
    let final_volume = volume(&shot.mesh(voxel).unwrap().unwrap());
    eprintln!("mesh: {initial:.8} -> {final_volume:.8} m^3; markers {marker:.8} m^3");
    assert!(initial > 0.5 * marker);
    assert!((final_volume / initial - 1.).abs() < 0.025);
    assert_eq!(marker, shot.marker_volume());
    for (new, old) in shot.particles().iter().zip(&liquid.particles) {
        assert!(new.velocity.abs_diff_eq(velocity, 2e-5));
        assert!(
            new.position
                .abs_diff_eq(old.position + velocity * 0.2, 2e-5)
        );
    }
}

#[test]
fn pressure_projected_pour_rewinds_with_spray_and_respects_curved_solids() {
    let ball = Sdf::sphere(vec3(-0.024, 0.085, 0.), 0.05).unwrap();
    let liquid = Liquid {
        emitters: vec![Default::default()],
        obstacles: vec![ball.clone()],
        ..Default::default()
    };
    let options = Flip {
        spray_rate: 120.,
        spray_threshold: 0.06,
        max_spray: 40,
        ..Default::default()
    };
    let mut shot = liquid.flip_solver(options).unwrap();
    let time = Duration::from_millis(260);
    shot.seek(time).unwrap();
    let snapshot = shot.particles().to_vec();
    let tracers = shot.spray().to_vec();
    assert!(!tracers.is_empty() && tracers.len() <= 40);
    assert_eq!(snapshot.len(), 139);
    for p in &snapshot {
        assert!(ball.distance(p.position) >= liquid.spacing * 0.5 - 1e-5);
    }
    for s in &tracers {
        assert!(ball.distance(s.position) >= s.radius);
    }
    let stats = shot.projection();
    shot.seek(Duration::from_millis(320)).unwrap();
    shot.seek(Duration::ZERO).unwrap();
    assert!(shot.spray().is_empty() && shot.projection().is_none());
    shot.seek(time).unwrap();
    assert_eq!(shot.particles(), snapshot);
    assert_eq!(shot.spray(), tracers);
    assert_eq!(shot.projection(), stats);
}

#[test]
fn fitted_surface_tracks_incoming_volume_across_solid_impacts() {
    let liquid = Liquid {
        emitters: vec![Default::default()],
        obstacles: vec![Sdf::sphere(vec3(-0.04, 0.1, 0.), 0.055).unwrap()],
        ..Default::default()
    };
    let mut shot = liquid.flip_solver(Flip::default()).unwrap();
    for ms in [80, 180, 360] {
        shot.seek(Duration::from_millis(ms)).unwrap();
        let mesh = shot.volume_mesh(liquid.spacing * 0.5).unwrap().unwrap();
        let measured = volume(&mesh);
        let target = shot.marker_volume();
        eprintln!("{ms} ms: mesh {measured:.8} m^3, markers {target:.8} m^3");
        assert!((measured / target - 1.).abs() < 0.001);
    }
}

#[test]
fn pic_damps_subcell_motion_while_flip_retains_it() {
    let mut liquid = enclosure();
    let center = Vec3::splat(0.125);
    liquid.particles = vec![
        Particle {
            position: center,
            velocity: Vec3::X,
        },
        Particle {
            position: center,
            velocity: Vec3::NEG_X,
        },
    ];
    let run = |flip_ratio| {
        let mut shot = liquid
            .flip_solver(Flip {
                flip_ratio,
                ..Default::default()
            })
            .unwrap();
        shot.seek(Duration::from_millis(5)).unwrap();
        shot.particles()[0].velocity.x
    };
    assert!(run(0.).abs() < 1e-6);
    assert!((run(1.) - 1.).abs() < 1e-6);
}

#[test]
fn invalid_parameters_and_oversize_domains_are_rejected() {
    let mut liquid = enclosure();
    for option in [
        Flip {
            flip_ratio: 1.1,
            ..Default::default()
        },
        Flip {
            pressure_iterations: 0,
            ..Default::default()
        },
        Flip {
            tolerance: f32::NAN,
            ..Default::default()
        },
    ] {
        assert!(liquid.flip_solver(option).is_err());
    }
    liquid.spacing = 1e-5;
    assert!(liquid.flip_solver(Flip::default()).is_err());
    let mut liquid = enclosure();
    liquid.obstacles.push(Sdf::new(|_| f32::NAN));
    assert!(liquid.flip_solver(Flip::default()).is_err());
}

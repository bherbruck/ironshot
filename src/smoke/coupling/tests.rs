use super::*;
use crate::rigid::{Body, Shape, World};
use glam::{DVec3, vec3};

fn setup(mass: f32) -> (Plume, World, GasBody) {
    let plume = Plume {
        cells: [18, 16, 14],
        min: vec3(-0.9, -0.8, -0.7),
        cell_size: 0.1,
        ticks_per_second: 40,
        sources: vec![],
        pressure_iterations: 65,
        drag: 0.,
        vorticity: 0.,
        ..Default::default()
    };
    let mut world = World::default();
    world.floor = None;
    world.gravity = Vec3::ZERO;
    world.ticks_per_second = plume.ticks_per_second;
    let half = vec3(0.11, 0.31, 0.21);
    let id = world
        .add_body(Body {
            shape: Shape::Box { half },
            mass,
            position: vec3(0.103, -0.009, 0.001),
            ..Default::default()
        })
        .unwrap();
    let shape = Sdf::rounded_box(Vec3::ZERO, half, 0.).unwrap();
    (plume, world, GasBody::new(id, shape, half.length()))
}

// Count every pressure-corrected MAC degree of freedom exactly once,
// including both open ends of the domain. Blocked speeds belong to the
// rigid velocity Jacobian and must never be counted as fluid inertia.
fn momentum(gas: &Solver<'_>, density: f32) -> (DVec3, DVec3, f64) {
    let grid = gas.grid;
    let mass = f64::from(density) * f64::from(grid.cell).powi(3);
    let mut linear = DVec3::ZERO;
    let mut angular = DVec3::ZERO;
    let mut energy = 0.;
    grid.each(|i, p| {
        if gas.walls.solid[i] {
            return;
        }
        let center = grid.world(p).as_dvec3();
        for (k, s) in grid.strides.into_iter().enumerate() {
            let mut add = |j: usize| {
                let u = f64::from(gas.velocity[j][k] + gas.config.wind[k]);
                let impulse = DVec3::AXES[k] * mass * u;
                linear += impulse;
                angular += center.cross(impulse);
                energy += 0.5 * mass * u * u;
            };
            if !gas.walls.solid[i + s] {
                add(i);
            }
            if p[k] == 1. {
                add(i - s);
            }
        }
    });
    (linear, angular, energy)
}

#[test]
fn projected_gas_and_body_conserve_linear_and_angular_momentum() {
    let (plume, world, link) = setup(0.075);
    let links = [link];
    let rho = 1.2;
    let mut shot = plume.coupled(&world, &links, rho).unwrap();
    let body = shot.rigid.bodies()[0];
    let (inv_mass, inv_inertia) = shot.rigid.mobility(0);
    shot.exchange.mobility(0, inv_mass, inv_inertia);
    let gas = &mut shot.gas;
    gas.grid.each(|i, p| {
        let r = gas.grid.world(p) - vec3(-0.14, 0.22, 0.);
        gas.velocity[i].x = 4. * (-r.length_squared() * 18.).exp();
    });
    gas.walls.seal(gas.grid, &mut gas.velocity, Vec3::ZERO);
    let before = momentum(gas, rho);
    gas.project_with(Some(&mut shot.exchange));
    let after = momentum(gas, rho);
    let hit = shot.exchange.impulse(0);
    let v = gas.walls.motion.as_ref().unwrap().poses[0];
    let p = f64::from(body.mass) * v.velocity.as_dvec3();
    let l = (inv_inertia.inverse() * v.angular_velocity).as_dvec3();
    let delta_p = after.0 + p - before.0;
    let delta_l = after.1 + l + body.position.as_dvec3().cross(p) - before.1;
    let energy =
        after.2 + 0.5 * (p.dot(v.velocity.as_dvec3()) + l.dot(v.angular_velocity.as_dvec3()));
    eprintln!(
        "pressure transfer {hit:?}, ΔP={delta_p}, ΔL={delta_l}, energy {} -> {energy}",
        before.2
    );
    assert!(hit.linear.x > 0.01 && hit.angular.z < -0.001);
    assert!(p.abs_diff_eq(hit.linear.as_dvec3(), 1e-7));
    assert!(l.abs_diff_eq(hit.angular.as_dvec3(), 1e-7));
    assert!(delta_p.length() < 1e-7 && delta_l.length() < 1e-7);
    assert!(energy < before.2);
    assert!(gas.stats.divergence_after < gas.stats.divergence_before * 0.001);
}

#[test]
fn moving_piston_pushes_air_and_receives_reaction() {
    let (plume, mut world, link) = setup(0.125);
    world
        .impulse(0, Duration::ZERO, Vec3::ZERO, Vec3::X * 0.25)
        .unwrap();
    let links = [link];
    let mut shot = plume.coupled(&world, &links, 1.2).unwrap();
    shot.seek(Duration::from_millis(25)).unwrap();
    let b = shot.rigid().bodies()[0];
    let gas = shot.gas();
    let load = shot.impulses()[0];
    let velocity = gas.sample(Vec3::X * 0.375).velocity;
    eprintln!("reaction {load:?}, downstream air {velocity}, part {b:?}");
    assert!(load.linear.x < -0.01);
    assert!(velocity.x > 0.2);
    assert!(gas.pressure_stats().unwrap().substeps >= 2);
    assert!((b.mass * b.velocity - Vec3::X * 0.25).abs_diff_eq(load.linear, 1e-6));
    assert!(
        gas.obstacle_velocity(b.position)
            .unwrap()
            .abs_diff_eq(b.velocity, 1e-6)
    );
}

#[test]
fn lighter_than_displaced_air_has_stable_added_mass_response() {
    for mass in [0.002, 0.2, 2.] {
        let (mut plume, world, link) = setup(mass);
        plume.wind = Vec3::X * 2.;
        let links = [link];
        let mut shot = plume.coupled(&world, &links, 1.2).unwrap();
        shot.seek(Duration::from_millis(25)).unwrap();
        let v = shot.rigid().bodies()[0].velocity.x;
        let load = shot.impulses()[0];
        eprintln!("mass {mass}, velocity {v}, {load:?}");
        assert!(v > 0. && v < 2.05);
        assert!((v * mass - load.linear.x).abs() < 1e-6);
    }
}

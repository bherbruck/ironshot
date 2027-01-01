//! cargo run --release --no-default-features --example impact
//! A 90 m/s ball meets a 4 mm plate between two 40 Hz simulation ticks.
use ironshot::{
    glam::{Vec3, vec3},
    rigid::{Body, CcdOptions, Shape, World},
};
use std::{error::Error, time::Duration};

fn main() -> Result<(), Box<dyn Error>> {
    let mut world = World::default();
    world.gravity = Vec3::ZERO;
    world.floor = None;
    world.ticks_per_second = 40;
    world.add_body(Body {
        shape: Shape::Box {
            half: vec3(0.002, 0.5, 0.2),
        },
        mass: 0.,
        ..Default::default()
    })?;
    let ball = world.add_body(Body {
        shape: Shape::Sphere { radius: 0.025 },
        position: Vec3::NEG_X * 0.75,
        velocity: Vec3::X * 90.,
        restitution: 0.8,
        ..Default::default()
    })?;

    let mut swept = world.clone();
    swept.ccd = Some(CcdOptions::default());
    let mut ordinary = world.solver()?;
    let mut continuous = swept.solver()?;
    println!(" time (ms)   discrete x (m)   swept x (m)    swept vx (m/s)");
    for ms in [0, 4, 7, 8, 9, 12, 25] {
        let time = Duration::from_millis(ms);
        ordinary.seek(time)?;
        continuous.seek(time)?;
        let a = ordinary.bodies()[ball];
        let b = continuous.bodies()[ball];
        println!(
            "{ms:10}   {:14.5}   {:11.5}    {:14.3}",
            a.position.x, b.position.x, b.velocity.x
        );
    }
    // The ball's center travels 0.723 m to first touch. Its remaining
    // 1.527 m of free travel becomes a rebound at 80% of its initial speed.
    assert!((continuous.bodies()[ball].position.x + 1.2486).abs() < 1e-4);
    Ok(())
}

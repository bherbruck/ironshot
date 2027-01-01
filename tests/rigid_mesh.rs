use ironshot::{
    Instance, Material, Mesh, Scene, geometry,
    glam::{Mat3, Mat4, Quat, Vec3, vec2, vec3},
    rigid::{Body, CcdOptions, RigidError, Shape, World},
};
use std::time::Duration;

const TICK: Duration = Duration::from_millis(50);

fn scene() -> World {
    let mut world = World::default();
    world.gravity = Vec3::ZERO;
    world.floor = None;
    world.ticks_per_second = 20;
    world.iterations = 32;
    world.ccd = Some(CcdOptions::default());
    world
}

fn ring(inner: f32, outer: f32) -> Mesh {
    collar(inner, outer, 20)
}

fn collar(inner: f32, outer: f32, segments: u32) -> Mesh {
    geometry::lathe_profile(
        &[
            vec2(inner, -0.05),
            vec2(outer, -0.05),
            vec2(outer, 0.05),
            vec2(inner, 0.05),
            vec2(inner, -0.05),
        ],
        segments,
        35.,
    )
    .unwrap()
}

fn free(shape: Shape, position: Vec3, velocity: Vec3) -> Body {
    Body {
        shape,
        position,
        velocity,
        friction: 0.,
        restitution: 0.5,
        ..Default::default()
    }
}

#[test]
fn volume_centroid_and_inertia_include_reflected_instance_scale() {
    let mut world = scene();
    let cube = geometry::cuboid(vec3(1., 2., 3.)).unwrap();
    let points = cube
        .positions()
        .iter()
        .map(|&p| p + vec3(7., 2., 1.))
        .collect();
    let mesh = Mesh::new(points, cube.indices().to_vec()).unwrap();
    let mut visuals = Scene::default();
    let transform = Mat4::from_scale_rotation_translation(
        vec3(-2., 2., 1.),
        Quat::from_rotation_y(0.4),
        vec3(7., -1., 9.),
    );
    visuals.push(Instance::new(mesh, Material::default()).with_transform(transform));
    let body = world.mesh_body(&visuals.instances[0], 2.).unwrap();
    let m = world.mesh_properties(body.shape).unwrap();
    assert!((m.volume - 24.).abs() < 1e-5);
    assert!(
        body.position
            .abs_diff_eq(transform.transform_point3(vec3(7., 2., 1.)), 2e-6)
    );
    let basis = Mat3::from_rotation_y(0.4);
    let reference = basis * Mat3::from_diagonal(vec3(25., 13., 20.) / 12.) * basis.transpose();
    assert!(m.unit_inertia.abs_diff_eq(reference, 2e-6));
    world.attach(&visuals.instances[0], body).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    solver.apply(&mut visuals).unwrap();
    assert!(visuals.instances[0].transform.abs_diff_eq(transform, 2e-6));
}

#[test]
fn sphere_and_hull_can_pass_through_a_moving_annulus() {
    for kind in 0..3 {
        let mut world = scene();
        let hole = world.mesh_shape(&ring(0.45, 0.9)).unwrap();
        let plug = geometry::cuboid(Vec3::splat(0.32)).unwrap();
        let shape = match kind {
            0 => Shape::Sphere { radius: 0.18 },
            1 => world.convex_shape(&plug).unwrap(),
            _ => world.mesh_shape(&plug).unwrap(),
        };
        world
            .add_body(free(hole, Vec3::ZERO, 2. * Vec3::Y))
            .unwrap();
        world
            .add_body(free(shape, 1.2 * Vec3::Y, -60. * Vec3::Y))
            .unwrap();
        let mut solver = world.solver().unwrap();
        solver.seek(TICK).unwrap();
        assert!(solver.impacts().is_empty());
        assert!(
            solver.bodies()[1]
                .position
                .abs_diff_eq(-1.8 * Vec3::Y, 1e-5)
        );
    }
}

#[test]
fn off_center_strike_conserves_momentum_and_records_the_subtick_impulse() {
    let mut world = scene();
    let hole = world.mesh_shape(&ring(0.45, 0.9)).unwrap();
    let mut target = free(hole, Vec3::ZERO, 2. * Vec3::Y);
    target.mass = 3.;
    world.add_body(target).unwrap();
    world
        .add_body(free(
            Shape::Sphere { radius: 0.1 },
            vec3(0.7, 1.2, 0.),
            -60. * Vec3::Y,
        ))
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    let states = solver.bodies().to_vec();
    let contacts = solver.impacts().to_vec();
    let hit = contacts
        .iter()
        .find(|hit| hit.normal_impulse > 0.1)
        .unwrap();
    assert_eq!((hit.a, hit.b), (0, Some(1)));
    assert!(
        (hit.time.as_secs_f64() - 1.05 / 62.).abs() < 2e-6,
        "{hit:?}"
    );
    assert!(states[0].angular_velocity.z < -1.);
    let momentum = states[0].velocity * 3. + states[1].velocity;
    assert!(momentum.abs_diff_eq(-54. * Vec3::Y, 2e-4), "{states:?}");
    let transfer: Vec3 = contacts.iter().map(|c| c.impulse()).sum();
    assert!(transfer.abs_diff_eq((states[0].velocity - target.velocity) * 3., 2e-4));
    solver.seek(Duration::from_millis(12)).unwrap();
    assert!(solver.impacts().is_empty());
    solver.seek(Duration::from_millis(23)).unwrap();
    assert!(solver.impacts().iter().any(|c| c.normal_impulse > 0.1));
    solver.seek(TICK).unwrap();
    assert_eq!(states, solver.bodies());
    assert_eq!(contacts, solver.impacts());
    solver.seek(TICK + Duration::from_millis(2)).unwrap();
    solver.seek(TICK).unwrap();
    assert_eq!(contacts, solver.impacts());
}

#[test]
fn mesh_vs_convex_and_mesh_vs_box_share_the_impulse_response() {
    for kind in 0..3 {
        let mut world = scene();
        let cube = geometry::cuboid(Vec3::splat(0.2)).unwrap();
        let a = world.mesh_shape(&cube).unwrap();
        let b = match kind {
            0 => Shape::Box {
                half: Vec3::splat(0.1),
            },
            1 => world.convex_shape(&cube).unwrap(),
            _ => a,
        };
        world
            .add_body(free(a, -0.35 * Vec3::X, 10. * Vec3::X))
            .unwrap();
        world
            .add_body(free(b, 0.35 * Vec3::X, -4. * Vec3::X))
            .unwrap();
        let mut solver = world.solver().unwrap();
        solver.seek(TICK).unwrap();
        let bodies = solver.bodies();
        assert!(
            (bodies[0].velocity.x + 0.5).abs() < 0.002,
            "{kind} {bodies:?}"
        );
        assert!(
            (bodies[1].velocity.x - 6.5).abs() < 0.002,
            "{kind} {bodies:?}"
        );
        assert!(bodies[0].angular_velocity.length() < 0.01);
    }
}

#[test]
fn glancing_contact_obeys_clearance_and_the_coulomb_limit() {
    let mut world = scene();
    world.mesh_margin = 0.01;
    let surface = world.mesh_shape(&ring(0.3, 0.95)).unwrap();
    let mut plate = free(surface, Vec3::ZERO, Vec3::ZERO);
    plate.mass = 0.;
    plate.friction = 0.06;
    world.add_body(plate).unwrap();
    let mut ball = free(
        Shape::Sphere { radius: 0.1 },
        vec3(0.6, 0.36, -0.2),
        vec3(0., -10., 10.),
    );
    ball.friction = 0.06;
    world.add_body(ball).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    let hit = solver.impacts().first().unwrap();
    assert!((hit.time.as_secs_f32() - 0.02).abs() < 1e-6, "{hit:?}");
    assert!((hit.normal_impulse - 15.).abs() < 1e-4);
    assert!((hit.friction_impulse.length() - 0.9).abs() < 1e-4);
    assert!((solver.bodies()[1].velocity.z - 9.1).abs() < 1e-4);
    assert!(solver.bodies()[1].angular_velocity.x > 20.);
}

#[test]
fn pair_clearance_does_not_move_the_floor() {
    let mut world = scene();
    world.mesh_margin = 0.1;
    world.floor = World::default().floor;
    let shape = world.mesh_shape(&collar(0.2, 0.45, 96)).unwrap();
    world
        .add_body(free(shape, 0.95 * Vec3::Y, -30. * Vec3::Y))
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    let contact = solver.impacts().first().unwrap();
    assert_eq!(contact.b, None);
    assert!(
        (contact.time.as_secs_f32() - 0.03).abs() < 1e-6,
        "{contact:?}"
    );
    assert!((solver.bodies()[0].position.y - 0.35).abs() < 1e-4);
    assert!(solver.impacts().len() <= 24);
    assert!(solver.bodies()[0].angular_velocity.length() < 0.01);
}

#[test]
fn discrete_contact_on_coincident_side_walls_resolves_the_impacted_face() {
    let mut world = scene();
    world.ccd = None;
    let cube = geometry::cuboid(Vec3::splat(0.2)).unwrap();
    let shape = world.mesh_shape(&cube).unwrap();
    for side in [-1., 1.] {
        world
            .add_body(free(shape, side * 0.14 * Vec3::X, -side * Vec3::X))
            .unwrap();
    }
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    let body = solver.bodies()[0];
    assert!((body.velocity.x + 0.5).abs() < 1e-3, "{body:?}");
    assert!(body.angular_velocity.length() < 1e-3, "{body:?}");
    assert!(
        solver
            .impacts()
            .iter()
            .any(|c| (c.depth - 0.02).abs() < 1e-6)
    );
}

#[test]
fn two_concave_solids_collide_without_filling_their_bores() {
    let mut world = scene();
    let lower = world.mesh_shape(&collar(0.27, 0.55, 96)).unwrap();
    let upper = world.mesh_shape(&collar(0.21, 0.43, 96)).unwrap();
    world
        .add_body(free(lower, -0.2 * Vec3::Y, 5. * Vec3::Y))
        .unwrap();
    let mut body = free(upper, 0.2 * Vec3::Y, -5. * Vec3::Y);
    body.rotation = Quat::from_rotation_y(0.13);
    world.add_body(body).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    let parts = solver.bodies();
    assert!((parts[0].velocity.y + 2.5).abs() < 0.01, "{parts:?}");
    assert!((parts[1].velocity.y - 2.5).abs() < 0.01, "{parts:?}");
    assert!(parts.iter().all(|p| p.angular_velocity.length() < 0.01));
}

#[test]
fn perpendicular_beams_collide_where_no_vertex_enters_either_solid() {
    let mut world = scene();
    let beam = world
        .mesh_shape(&geometry::cuboid(vec3(2., 0.04, 0.12)).unwrap())
        .unwrap();
    world
        .add_body(free(beam, -0.25 * Vec3::Y, 20. * Vec3::Y))
        .unwrap();
    let mut body = free(beam, 0.25 * Vec3::Y, -20. * Vec3::Y);
    body.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    world.add_body(body).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    assert!(
        solver.bodies()[0].velocity.y < -9.8,
        "{:?}",
        solver.bodies()
    );
    assert!(solver.bodies()[1].velocity.y > 9.8);
}

#[test]
fn rotation_alone_can_sweep_a_mesh_into_a_sphere() {
    let mut world = scene();
    let beam = world
        .mesh_shape(&geometry::cuboid(vec3(2., 0.08, 0.14)).unwrap())
        .unwrap();
    let mut rotor = free(beam, Vec3::ZERO, Vec3::ZERO);
    rotor.angular_velocity = 10. * Vec3::Z;
    world.add_body(rotor).unwrap();
    world
        .add_body(free(
            Shape::Sphere { radius: 0.06 },
            vec3(0.8, 0.22, 0.),
            Vec3::ZERO,
        ))
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    assert!(solver.bodies()[1].velocity.y > 1., "{:?}", solver.bodies());
    assert!(solver.bodies()[0].angular_velocity.z < 10.);
}

#[test]
fn reject_open_or_inward_mesh_and_bound_dense_contact_work() {
    let mut world = scene();
    let open = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]]).unwrap();
    assert_eq!(world.mesh_shape(&open), Err(RigidError::Mesh));
    let solid = ring(0.1, 0.5);
    let reversed = Mesh::new(
        solid.positions().to_vec(),
        solid.indices().iter().map(|&[a, b, c]| [b, a, c]).collect(),
    )
    .unwrap();
    assert_eq!(world.mesh_shape(&reversed), Err(RigidError::Mesh));
    let shape = world.mesh_shape(&solid).unwrap();
    world.add_body(free(shape, Vec3::ZERO, Vec3::ZERO)).unwrap();
    world
        .add_body(free(shape, Vec3::X * 0.2, Vec3::ZERO))
        .unwrap();
    world.mesh_test_limit = 1;
    let mut solver = world.solver().unwrap();
    assert_eq!(solver.seek(TICK), Err(RigidError::MeshBudget));
    solver.seek(Duration::ZERO).unwrap();
    assert!(solver.impacts().is_empty());
}

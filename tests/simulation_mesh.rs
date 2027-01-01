use ironshot::{
    Mesh, Transform,
    animation::{Channel, Keyframe},
    geometry,
    glam::{Mat4, Vec3, vec3},
    simulation::{ClothGrid, MeshCollider, Particle, SimulationError, World},
};
use std::time::Duration;

const TICK: Duration = Duration::from_millis(10);

fn triangle(y: f32) -> Mesh {
    Mesh::new(
        vec![vec3(-4., y, -4.), vec3(0., y, 4.), vec3(4., y, -4.)],
        vec![[0, 1, 2]],
    )
    .unwrap()
}

fn prepare(world: &mut World) {
    world.ticks_per_second = 100;
    world.gravity = Vec3::ZERO;
    world.damping = 0.;
}

fn shoot(collider: MeshCollider, position: Vec3, velocity: Vec3) -> Particle {
    let mut world = World::default();
    prepare(&mut world);
    world.add_mesh(collider).unwrap();
    world
        .add_particle(Particle {
            position,
            velocity,
            ..Default::default()
        })
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    solver.particles()[0]
}

#[test]
fn fast_impacts_on_both_sides_apply_restitution_and_coulomb_friction() {
    for side in [-1., 1.] {
        for radius in [0., 0.025] {
            let mut surface = MeshCollider::new(triangle(0.));
            surface.thickness = radius;
            surface.restitution = 0.5;
            surface.friction = 0.01;
            let p = shoot(surface, Vec3::Y * side, vec3(10., -500. * side, 0.));
            assert!((p.position.y - side * radius).abs() < 1e-5, "{p:?}");
            assert!(
                p.velocity.abs_diff_eq(vec3(2.5, 250. * side, 0.), 1e-4),
                "{p:?}"
            );
        }
    }
}

#[test]
fn clearance_rounds_boundaries_but_leaves_near_misses_alone() {
    let mesh = Mesh::new(
        vec![vec3(0., 0., -2.), vec3(-2., 0., 0.), vec3(0., 0., 2.)],
        vec![[0, 1, 2]],
    )
    .unwrap();
    let mut surface = MeshCollider::new(mesh);
    surface.thickness = 0.1;
    surface.friction = 0.;
    let hit = shoot(surface.clone(), vec3(0.06, 1., 0.), -200. * Vec3::Y);
    assert!(hit.position.x > 0.1, "{hit:?}");
    assert!(hit.position.length() >= 0.09999);
    assert!(hit.velocity.x > 0., "{hit:?}");
    let miss = shoot(surface, vec3(0.101, 1., 0.), -200. * Vec3::Y);
    assert!(miss.position.abs_diff_eq(vec3(0.101, -1., 0.), 1e-5));
}

#[test]
fn a_fast_oblique_strike_retains_rebound_after_sliding_off_the_face() {
    let mut surface = MeshCollider::new(triangle(0.));
    surface.thickness = 0.01;
    surface.friction = 0.;
    surface.restitution = 0.25;
    // The particle strikes at x=1.485. Its tangential travel would put
    // the endpoint at x=6, well outside the finite triangle.
    let particle = shoot(surface, Vec3::Y, vec3(600., -400., 0.));
    assert!(
        particle.position.abs_diff_eq(vec3(6., 0.01, 0.), 2e-5),
        "{particle:?}"
    );
    assert!(
        particle.velocity.abs_diff_eq(vec3(600., 100., 0.), 2e-4),
        "{particle:?}"
    );
}

#[test]
fn conveyor_lifts_and_transfers_material_velocity() {
    let mut surface = MeshCollider::new(triangle(-0.5));
    surface.thickness = 0.01;
    surface.motion = Some(
        Channel::new([
            Keyframe::new(Duration::ZERO, Transform::IDENTITY),
            Keyframe::new(
                TICK,
                Transform {
                    translation: vec3(0.25, 1., 0.),
                    ..Default::default()
                },
            ),
        ])
        .unwrap(),
    );
    let p = shoot(surface, Vec3::ZERO, Vec3::ZERO);
    assert!((p.position.y - 0.51).abs() < 2e-6, "{p:?}");
    assert!(p.velocity.abs_diff_eq(vec3(25., 100., 0.), 1e-4), "{p:?}");
}

#[test]
fn outward_solid_recovers_an_embedded_particle_without_launch() {
    let mut body = MeshCollider::new(geometry::cuboid(Vec3::splat(2.)).unwrap());
    body.transform = Mat4::from_translation(Vec3::X * 3.);
    body.thickness = 0.04;
    body.solid = true;
    let p = shoot(body, vec3(3., 0.7, 0.), Vec3::ZERO);
    assert!(p.position.abs_diff_eq(vec3(3., 1.04, 0.), 1e-6), "{p:?}");
    assert!(p.velocity.length() < 1e-5);
}

fn quad() -> World {
    let mut world = World::cloth(ClothGrid {
        cols: 1,
        rows: 1,
        width: 2.,
        depth: 2.,
        center: Vec3::ZERO,
        ..Default::default()
    })
    .unwrap();
    prepare(&mut world);
    world.iterations = 1;
    world
}

#[test]
fn small_deforming_tool_between_cloth_vertices_pushes_the_face() {
    let points = vec![
        vec3(0.55, -0.1, -0.4),
        vec3(0.5, -0.1, -0.4),
        vec3(0.5, -0.1, -0.45),
    ];
    let mut surface = MeshCollider::new(Mesh::new(points.clone(), vec![[0, 1, 2]]).unwrap());
    surface
        .set_vertices(TICK, vec![points[0] + Vec3::Y * 0.2, points[1], points[2]])
        .unwrap();
    let halfway = surface.positions_at(TICK / 2).unwrap();
    assert!(halfway[0].y.abs() < 1e-6);
    assert_eq!(halfway[1], points[1]);
    let mut world = quad();
    world.pin(0).unwrap();
    world.add_mesh(surface).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    let stats = solver.contact_stats();
    assert_eq!(stats.vertex_face, 0);
    assert_eq!(stats.edge_edge, 0);
    assert_eq!(stats.face_vertex, 1);
    let cloth = solver.particles();
    assert_eq!(cloth[0].position, vec3(-1., 0., -1.));
    assert!(cloth[1].position.y > 0.1);
    // Material coordinates of the tool tip in triangle [0,3,1].
    let surface_y = 0.3 * cloth[3].position.y + 0.475 * cloth[1].position.y;
    assert!((surface_y - 0.101).abs() < 1e-5, "{surface_y}");
}

#[test]
fn two_long_edges_intersect_between_all_four_endpoints() {
    let vertices = vec![
        vec3(0., -0.1, -2.),
        vec3(0., -0.1, 2.),
        vec3(0.02, -0.1, 2.),
    ];
    let mut tool = MeshCollider::new(Mesh::new(vertices.clone(), vec![[0, 1, 2]]).unwrap());
    tool.set_vertices(
        TICK,
        vertices
            .into_iter()
            .map(|p| p + 0.2 * Vec3::Y)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let mut world = quad();
    world.add_mesh(tool).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    let stats = solver.contact_stats();
    assert_eq!(stats.vertex_face, 0);
    assert_eq!(stats.face_vertex, 0);
    assert!(stats.edge_edge > 0);
    let cloth = solver.particles();
    assert!((cloth[0].position.y + cloth[1].position.y) * 0.5 >= 0.10099);
}

#[test]
fn cloth_drapes_on_a_cad_box_and_replays_after_fractional_seeks() {
    let mut world = World::cloth(ClothGrid {
        cols: 8,
        rows: 8,
        center: Vec3::Y * 0.6,
        ..Default::default()
    })
    .unwrap();
    world.ticks_per_second = 100;
    let mut surface = MeshCollider::new(geometry::cuboid(vec3(0.55, 0.5, 0.55)).unwrap());
    surface.thickness = 0.005;
    world.add_mesh(surface).unwrap();
    let mut solver = world.solver().unwrap();
    let time = Duration::from_millis(415);
    solver.seek(time).unwrap();
    let expected = solver.particles().to_vec();
    assert!(expected[40].position.y >= 0.2549, "{:?}", expected[40]);
    assert!(expected[0].position.y < 0.18, "{:?}", expected[0]);
    solver.seek(Duration::from_millis(527)).unwrap();
    solver.seek(Duration::from_millis(33)).unwrap();
    solver.seek(time).unwrap();
    assert_eq!(solver.particles(), expected);
    assert_eq!(solver.mesh().unwrap().positions().len(), 81);
}

#[test]
fn perpendicular_stops_retain_both_velocity_constraints() {
    let mut vertices = triangle(0.).positions().to_vec();
    vertices.extend([vec3(0., -4., -4.), vec3(0., 4., -4.), vec3(0., 0., 4.)]);
    let mut surface = MeshCollider::new(Mesh::new(vertices, vec![[0, 1, 2], [3, 4, 5]]).unwrap());
    surface.thickness = 0.01;
    surface.friction = 0.;
    surface.restitution = 0.25;
    let p = shoot(surface, vec3(0.5, 0.5, 0.), vec3(-200., -100., 3.));
    assert!(
        p.position.abs_diff_eq(vec3(0.01, 0.01, 0.03), 1e-5),
        "{p:?}"
    );
    assert!(p.velocity.abs_diff_eq(vec3(50., 25., 3.), 2e-4), "{p:?}");
}

#[test]
fn refit_and_shape_replacement_are_independent_of_seek_order() {
    let mut world = World::default();
    prepare(&mut world);
    let mut surface = MeshCollider::new(triangle(-1.));
    surface
        .set_vertices(TICK, triangle(0.).positions())
        .unwrap();
    surface
        .set_vertices(TICK, triangle(-0.1).positions())
        .unwrap();
    let mut end = triangle(0.4).positions().to_vec();
    end[1].y = 0.6;
    surface.set_vertices(TICK * 2, end).unwrap();
    assert_eq!(
        surface.positions_at(TICK).unwrap(),
        triangle(-0.1).positions()
    );
    world.add_mesh(surface).unwrap();
    world.add_particle(Particle::default()).unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK * 2).unwrap();
    let expected = solver.particles().to_vec();
    assert!(expected[0].position.y > 0.49, "{expected:?}");
    solver.seek(TICK * 5).unwrap();
    solver.seek(TICK / 2).unwrap();
    assert_eq!(solver.particles()[0].position, Vec3::ZERO);
    solver.seek(TICK * 2).unwrap();
    assert_eq!(solver.particles(), expected);
}

#[test]
fn disjoint_triangles_are_rejected_before_the_pair_budget() {
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    for i in 0..1024u32 {
        let offset = Vec3::X * (i as f32 * 10.);
        vertices.extend(triangle(0.).positions().iter().map(|&p| p + offset));
        faces.push([3 * i, 3 * i + 1, 3 * i + 2]);
    }
    let mut world = World::default();
    prepare(&mut world);
    world.mesh_contact_limit = world.iterations.into();
    world
        .add_mesh(MeshCollider::new(Mesh::new(vertices, faces).unwrap()))
        .unwrap();
    world
        .add_particle(Particle {
            position: Vec3::Y,
            velocity: -200. * Vec3::Y,
            ..Default::default()
        })
        .unwrap();
    let mut solver = world.solver().unwrap();
    solver.seek(TICK).unwrap();
    assert_eq!(solver.contact_stats().candidates, world.mesh_contact_limit);
    assert!((solver.particles()[0].position.y - 0.001).abs() < 1e-6);
}

#[test]
fn invalid_geometry_and_dense_contact_work_fail_explicitly() {
    let mut world = World::default();
    prepare(&mut world);
    let mut shape = MeshCollider::new(triangle(0.));
    assert!(shape.set_vertices(TICK, vec![Vec3::ZERO; 2]).is_err());
    assert!(shape.set_vertices(TICK, vec![Vec3::NAN; 3]).is_err());
    shape.transform = Mat4::ZERO;
    assert!(world.add_mesh(shape).is_err());
    let empty = Mesh::new(vec![Vec3::ZERO; 3], vec![[0, 1, 2]]).unwrap();
    assert!(world.add_mesh(MeshCollider::new(empty)).is_err());
    world.add_mesh(MeshCollider::new(triangle(0.))).unwrap();
    world
        .add_particle(Particle {
            position: Vec3::Y,
            velocity: -200. * Vec3::Y,
            ..Default::default()
        })
        .unwrap();
    world.mesh_contact_limit = 1;
    let mut solver = world.solver().unwrap();
    assert!(matches!(
        solver.seek(TICK),
        Err(SimulationError::ContactBudget)
    ));
    solver.seek(Duration::ZERO).unwrap();
    assert_eq!(solver.particles()[0].position, Vec3::Y);
}

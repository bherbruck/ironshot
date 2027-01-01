use super::*;
use crate::{Scene, geometry, rigid::World};
use glam::{Vec2, vec2, vec3};
use std::{collections::HashSet, time::Duration};

fn check_closed(shard: &Shard) {
    let mut edges = HashSet::new();
    let mut volume = 0.;
    let mut moment = DVec3::ZERO;
    assert_eq!(shard.mesh.indices().len(), shard.surfaces.len());
    for &[a, b, c] in shard.mesh.indices() {
        for pair in [(a, b), (b, c), (c, a)] {
            assert_ne!(pair.0, pair.1);
            assert!(edges.insert(pair), "duplicate oriented edge {pair:?}");
        }
        let [a, b, c] = [a, b, c].map(|i| shard.mesh.positions()[i as usize].as_dvec3());
        let v = a.dot(b.cross(c)) / 6.;
        assert!(v > 0., "inward or degenerate triangle");
        moment += v * (a + b + c) / 4.;
        volume += v;
    }
    assert!((volume - shard.volume).abs() < shard.volume * 3e-6);
    assert!((moment / volume).length() < 1e-5);
    for &(a, b) in &edges {
        assert!(edges.contains(&(b, a)), "open edge");
    }
    assert_eq!(
        shard.mesh.positions().len() + shard.mesh.indices().len(),
        edges.len() / 2 + 2
    );
}

fn check_split(split: &Fracture) {
    let mut adjacency = HashSet::new();
    for edge in &split.adjacency {
        let [i, j] = edge.shards;
        assert!(i < j && adjacency.insert((i, j)));
        assert!(edge.area > 0. && edge.center.is_finite());
        assert!(edge.normal.is_normalized());
        assert!(edge.normal.dot(split.shards[j].site - split.shards[i].site) > 0.);
        for (a, b, dir) in [(i, j, edge.normal), (j, i, -edge.normal)] {
            let s = &split.shards[a];
            let mut area = 0.;
            for (&tri, &kind) in s.mesh.indices().iter().zip(&s.surfaces) {
                if kind != (Surface::Cut { neighbor: b }) {
                    continue;
                }
                let [p, q, r] = tri.map(|k| s.mesh.positions()[k as usize]);
                let twice = (q - p).cross(r - p);
                assert!(twice.dot(dir) > 0.);
                area += 0.5 * f64::from(twice.length());
                assert!(dir.dot(p + s.pivot - edge.center).abs() < 1e-5);
            }
            assert!((area - edge.area).abs() < 1e-5 * edge.area.max(0.1));
        }
    }
    for (i, shard) in split.shards.iter().enumerate() {
        check_closed(shard);
        for &kind in &shard.surfaces {
            if let Surface::Cut { neighbor: j } = kind {
                assert!(adjacency.contains(&(i.min(j), i.max(j))));
            }
        }
    }
    assert!((split.total_volume() - split.source_volume).abs() < split.source_volume * 1e-8);
}

#[test]
fn exact_halves_and_cad_labels() {
    let mesh = geometry::cuboid(Vec3::splat(2.))
        .unwrap()
        .with_faces(vec![77; 12])
        .unwrap();
    let split = voronoi(
        &mesh,
        &[-Vec3::X * 0.5, Vec3::X * 0.5],
        Options {
            density: 2.,
            ..Default::default()
        },
    )
    .unwrap();
    check_split(&split);
    assert_eq!(split.adjacency.len(), 1);
    assert!((split.adjacency[0].area - 4.).abs() < 1e-10);
    for (i, part) in split.shards.iter().enumerate() {
        assert!(part.pivot.abs_diff_eq(Vec3::X * (i as f32 - 0.5), 1e-6));
        assert_eq!(part.inner_radius, 0.5);
        assert_eq!(part.mass, 8.);
        assert!(
            part.surfaces
                .iter()
                .all(|s| matches!(s, Surface::Exterior(77) | Surface::Cut { .. }))
        );
    }
}

#[test]
fn plane_through_existing_edges_and_cocircular_sites() {
    let mesh = geometry::cuboid(Vec3::splat(2.)).unwrap();
    let p = vec3(0.4, 0.4, 0.);
    check_split(&voronoi(&mesh, &[p, -p], Options::default()).unwrap());
    let q = vec3(-0.4, 0.4, 0.);
    let split = voronoi(&mesh, &[p, q, -p, -q], Options::default()).unwrap();
    check_split(&split);
    assert_eq!(split.adjacency.len(), 4);
    assert!(split.shards.iter().all(|s| (s.volume - 2.).abs() < 1e-10));
}

#[test]
fn seeded_impact_is_repeatable_and_preserves_mass_and_centroid() {
    let mesh = geometry::cuboid(vec3(1., 2., 3.)).unwrap();
    let seeds = Seeds {
        count: 48,
        seed: 902,
        impact: Some(Vec3::X * 0.5),
    };
    let options = Options {
        density: 720.,
        anisotropy: vec3(1., 0.3, 1.),
    };
    let a = generate(&mesh, seeds, options).unwrap();
    let b = generate(&mesh, seeds, options).unwrap();
    check_split(&a);
    assert_eq!(a.adjacency, b.adjacency);
    assert_eq!(a.shards.len(), seeds.count);
    assert!((a.shards.iter().map(|s| f64::from(s.mass)).sum::<f64>() - 4320.).abs() < 1e-3);
    let centroid = a
        .shards
        .iter()
        .map(|s| s.pivot.as_dvec3() * s.volume)
        .sum::<DVec3>()
        / a.source_volume;
    assert!(centroid.length() < 1e-6);
    let mut world = World::default();
    for (x, y) in a.shards.iter().zip(&b.shards) {
        x.body(&mut world).unwrap();
        assert_eq!(x.mesh.positions(), y.mesh.positions());
        assert_eq!(x.mesh.indices(), y.mesh.indices());
    }
}

#[test]
fn curved_solids_and_split_normals() {
    for mesh in [
        geometry::cylinder(1., 2., 32).unwrap(),
        geometry::sphere(1., 20, 10).unwrap(),
    ] {
        let split = generate(
            &mesh,
            Seeds {
                count: 12,
                ..Default::default()
            },
            Options::default(),
        )
        .unwrap();
        check_split(&split);
        let mut world = World::default();
        for shard in &split.shards {
            shard.body(&mut world).unwrap();
        }
    }
}

#[test]
fn shard_poses_and_bindings_are_seekable() {
    let mesh = geometry::cuboid(Vec3::splat(2.)).unwrap();
    let split = voronoi(&mesh, &[-Vec3::X * 0.5, Vec3::X * 0.5], Options::default()).unwrap();
    let mut scene = Scene::default();
    let mut world = World::default();
    world.floor = None;
    world.gravity = Vec3::ZERO;
    for shard in &split.shards {
        let mut b = shard.body(&mut world).unwrap();
        b.velocity = shard.pivot;
        let index = world.add_body(b).unwrap();
        for visual in shard
            .instances(Material::default(), Material::srgb([230, 100, 10]))
            .unwrap()
        {
            scene.push(visual);
            world.bind(index, scene.instances.last().unwrap()).unwrap();
        }
    }
    assert_eq!(scene.instances.len(), 4);
    let mut solver = world.solver().unwrap();
    for t in [1, 0, 1] {
        solver.seek(Duration::from_secs(t)).unwrap();
        solver.apply(&mut scene).unwrap();
        scene.validate().unwrap();
        for (i, obj) in scene.instances.iter().enumerate() {
            let expected = split.shards[i / 2].pivot * (1. + t as f32);
            assert!(obj.transform.w_axis.truncate().abs_diff_eq(expected, 1e-4));
        }
    }
}

#[test]
fn rejects_open_concave_and_invalid_inputs() {
    let outline = [
        Vec2::ZERO,
        vec2(2., 0.),
        vec2(2., 1.),
        Vec2::ONE,
        vec2(1., 2.),
        vec2(0., 2.),
    ];
    let concave = geometry::extrude(&outline, 1.).unwrap();
    let open = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]]).unwrap();
    for mesh in [concave, open] {
        assert!(matches!(
            generate(&mesh, Seeds::default(), Options::default()),
            Err(FractureError::InvalidSolid)
        ));
    }
    let mesh = geometry::cuboid(Vec3::ONE).unwrap();
    for sites in [vec![], vec![Vec3::ZERO; 2], vec![Vec3::NAN], vec![Vec3::X]] {
        assert!(matches!(
            voronoi(&mesh, &sites, Options::default()),
            Err(FractureError::Sites)
        ));
    }
    assert!(
        generate(
            &mesh,
            Seeds {
                impact: Some(Vec3::X),
                ..Default::default()
            },
            Options::default()
        )
        .is_err()
    );
}

#[test]
fn spinning_fragment_lands_on_its_rendered_vertices() {
    let mesh = geometry::cuboid(vec3(1., 2., 3.)).unwrap();
    let split = generate(
        &mesh,
        Seeds {
            count: 8,
            ..Seeds::default()
        },
        Options::default(),
    )
    .unwrap();
    let shard = &split.shards[0];
    let mut world = World::default();
    let mut body = shard.body(&mut world).unwrap();
    body.position = Vec3::Y * 2.;
    body.angular_velocity = vec3(-1., 2., 1.);
    world.add_body(body).unwrap();
    let mut solver = world.solver().unwrap();
    let end = Duration::from_secs(3);
    solver.seek(end).unwrap();
    let rested = solver.bodies()[0];
    let lowest = shard
        .mesh
        .positions()
        .iter()
        .map(|&p| rested.matrix().transform_point3(p).y)
        .fold(f32::INFINITY, f32::min);
    assert!(lowest.abs() < 0.002, "{lowest}");
    assert!(rested.position.y >= shard.inner_radius - 0.002);
    solver.seek(Duration::ZERO).unwrap();
    solver.seek(end).unwrap();
    assert_eq!(solver.bodies()[0], rested);
}

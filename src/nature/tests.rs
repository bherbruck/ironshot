use super::*;
use crate::Scene;
use std::time::Duration;

fn small(species: TreeSpecies) -> Tree {
    let mut spec = TreeSpec::new(species, 7., 42);
    spec.sites = 180;
    spec.leaves = 2;
    spec.grow().unwrap()
}

#[test]
fn five_species_have_pickable_foliage_and_valid_materials() {
    use TreeSpecies::*;
    for species in [Oak, Maple, Pine, Birch, Willow] {
        let tree = small(species);
        assert!(tree.leaf_count() > 100);
        let pose = tree.pose(Duration::ZERO, TreeWind::default()).unwrap();
        let mut scene = Scene::default();
        for part in pose.instances(tree.palette()) {
            assert!(part.mesh.uvs().is_some());
            assert!(part.mesh.normals().is_some());
            scene.push(part);
        }
        assert!(scene.instances.len() >= 2);
        scene.validate().unwrap();
    }
}

#[test]
fn pipe_flow_conserved_and_branch_lengths_survive_wind() {
    let tree = small(TreeSpecies::Oak);
    let pose = tree
        .pose(Duration::from_millis(123), TreeWind::default())
        .unwrap();
    let nodes = tree.nodes();
    let mut sum = vec![0_f32; nodes.len()];
    for (i, n) in nodes.iter().enumerate().skip(1) {
        let p = n.parent.unwrap();
        assert!(p < i);
        let length = n.position.distance(nodes[p].position);
        assert!((pose.nodes[i].distance(pose.nodes[p]) - length).abs() < 1e-5);
        sum[p] += n.radius.powf(2.3);
    }
    for (n, flow) in nodes[1..].iter().zip(&sum[1..]) {
        if *flow > 0. {
            assert!((n.radius.powf(2.3) / flow - 1.).abs() < 1e-5);
        }
    }
    assert_eq!(pose.nodes[0], Vec3::ZERO);
}

#[test]
fn wind_loops_exactly_and_preserves_topology() {
    let tree = small(TreeSpecies::Maple);
    let period = Duration::from_millis(3700);
    let wind = TreeWind {
        period: Some(period),
        ..Default::default()
    };
    let a = tree.pose(Duration::ZERO, wind).unwrap();
    let b = tree.pose(period, wind).unwrap();
    let c = tree.pose(period / 3, wind).unwrap();
    assert_eq!(a.nodes, b.nodes);
    assert_ne!(a.nodes, c.nodes);
    assert_eq!(a.bark.positions(), b.bark.positions());
    assert_eq!(a.bark.indices(), c.bark.indices());
    for i in 0..3 {
        if let Some(m) = &a.foliage[i] {
            assert_eq!(m.positions(), b.foliage[i].as_ref().unwrap().positions());
            assert_eq!(m.indices(), c.foliage[i].as_ref().unwrap().indices());
        }
    }
}

#[test]
fn bare_tree_and_calm_wind_return_the_rest_skeleton() {
    let spec = TreeSpec {
        leaves: 0,
        ..Default::default()
    };
    let tree = spec.grow().unwrap();
    let pose = tree
        .pose(
            Duration::MAX,
            TreeWind {
                velocity: Vec3::ZERO,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(tree.leaf_count(), 0);
    assert!(pose.foliage.iter().all(Option::is_none));
    assert!(
        pose.nodes
            .iter()
            .zip(tree.nodes())
            .all(|(p, n)| *p == n.position)
    );
}

#[test]
fn channels_are_seeded_and_forks_are_connected() {
    let spec = Discharge {
        bow: Vec3::Z * 0.2,
        ..Default::default()
    };
    let channel = spec.build().unwrap();
    assert_eq!(channel.channel()[0], spec.source);
    assert_eq!(*channel.channel().last().unwrap(), spec.sink);
    assert_eq!(channel.channel(), spec.build().unwrap().channel());
    assert_ne!(
        channel.channel(),
        Discharge { seed: 100, ..spec }.build().unwrap().channel()
    );
    let mut paths = vec![channel.channel()];
    for fork in channel.forks() {
        assert!(paths.iter().any(|p| p.contains(&fork[0])));
        paths.push(fork);
    }
    assert_eq!(paths.len(), 1 + usize::from(spec.forks) * 3);
    assert!((channel.light_samples(64).map(|(_, w)| w).sum::<f32>() - 1.).abs() < 1e-6);
}

#[test]
fn stepped_leader_return_and_cooling_use_real_emissive_meshes() {
    let arc = Discharge::default().build().unwrap();
    let env = ArcEnvelope::default();
    assert!(
        arc.instances(env.sample(Duration::ZERO))
            .unwrap()
            .is_empty()
    );
    let peak = env.leader + env.rise;
    assert_eq!(env.sample(peak), ArcFlash::PEAK);
    let full = arc.instances(ArcFlash::PEAK).unwrap();
    let partial = arc.instances(env.sample(env.leader / 2)).unwrap();
    assert!(partial[0].mesh.positions().len() < full[0].mesh.positions().len());
    assert!(full[0].material.emission.x > full[1].material.emission.x);
    assert!(full.iter().all(|p| p.material.is_valid()));
    let again = env.sample(peak + env.interval);
    assert!(again.intensity > env.sample(peak + env.interval / 2).intensity);
    assert_eq!(env.sample(Duration::from_secs(2)).intensity, 0.);
}

#[test]
fn rejects_bad_geometry_and_timing() {
    assert!(
        TreeSpec {
            height: f32::NAN,
            ..Default::default()
        }
        .grow()
        .is_err()
    );
    assert!(
        Discharge {
            sink: Vec3::Y,
            ..Default::default()
        }
        .build()
        .is_err()
    );
    let arc = Discharge::default().build().unwrap();
    assert!(
        arc.instances(ArcFlash {
            start: 0.88,
            reach: 0.1,
            intensity: 1.
        })
        .is_err()
    );
    let tree = small(TreeSpecies::Pine);
    assert!(
        tree.pose(
            Duration::ZERO,
            TreeWind {
                period: Some(Duration::ZERO),
                ..Default::default()
            }
        )
        .is_err()
    );
}

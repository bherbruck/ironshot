use super::*;
use glam::DVec3;

use crate::{
    geometry::StrandPoint,
    hair::{Clump, Groom, Playback, Settings},
};
use glam::vec3;

fn groom(paths: &[&[Vec3]], radius: f32) -> Groom {
    let paths: Vec<_> = paths
        .iter()
        .map(|points| {
            points
                .iter()
                .map(|&position| StrandPoint { position, radius })
                .collect::<Vec<_>>()
        })
        .collect();
    let mut hair = Groom::new(&paths.iter().map(Vec::as_slice).collect::<Vec<_>>()).unwrap();
    hair.settings = Settings {
        gravity: Vec3::ZERO,
        drag: 0.,
        damping: 0.,
        substeps: 1,
        iterations: 8,
        root_compliance: 1.,
        bend_compliance: 1.,
        ..Default::default()
    };
    hair.contacts = Some(FiberContacts::default());
    hair
}

fn span(guide: usize, index: usize) -> Span {
    Span {
        guide,
        index,
        length: 2.,
        arc: 0.,
    }
}

fn gap(g: &Groom, a: Span, b: Span) -> f64 {
    distance::closest(&a.segment(&g.guides), &b.segment(&g.guides), 0., 1.).gap
}

fn pose(g: &Groom) -> Vec<Vec3> {
    g.guides().flatten().map(|p| p.position).collect()
}

#[test]
fn exact_linear_taper_beats_a_dense_parameter_grid() {
    // Pseudorandom orientations and both signs of taper, including nearly
    // parallel axes and end-dominated spans.
    let mut seed = 1999_u32;
    let mut value = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed) / f64::from(u32::MAX)
    };
    let mut strand = || {
        let now = [0, 1].map(|_| DVec3::new(value(), value(), value()));
        Segment {
            old: now,
            now,
            radius: [value() * 0.23, value() * 0.23],
        }
    };
    for _ in 0..40 {
        let (a, b) = (strand(), strand());
        let best = distance::closest(&a, &b, 0., 1.);
        let radius = |s: &Segment, t: f64| s.radius[0] * (1. - t) + s.radius[1] * t;
        assert!(
            (best.separation(a.now, b.now).length()
                - radius(&a, best.a)
                - radius(&b, best.b)
                - best.gap)
                .abs()
                < 1e-12
        );
        for i in 0..=40 {
            for j in 0..=40 {
                let (s, t) = (i as f64 / 40., j as f64 / 40.);
                let sample = a.now[0]
                    .lerp(a.now[1], s)
                    .distance(b.now[0].lerp(b.now[1], t))
                    - radius(&a, s)
                    - radius(&b, t);
                assert!(best.gap <= sample + 1e-12);
            }
        }
    }
}

#[test]
fn segment_crossing_between_frames_keeps_material_sides_and_lengths() {
    let a = [-Vec3::X, Vec3::X];
    let b = [-Vec3::Y, Vec3::Y].map(|v| v + 0.1 * Vec3::Z);
    let mut hair = groom(&[&a, &b], 0.02);
    hair.guides[1].particles[1].velocity = -20. * Vec3::Z;
    let mut target: Vec<_> = hair.roots().collect();
    target[1].position.z = -0.1;
    hair.step_to(0.01, &target).unwrap();
    assert!(hair.contact_stats().swept > 0);
    for (guide, root) in hair.guides().zip(target) {
        assert_eq!(guide[0].position, root.position);
        assert!((guide[0].position.distance(guide[1].position) - 2.).abs() < 2e-6);
    }
    let separation = gap(&hair, span(0, 0), span(1, 0));
    assert!(separation >= -1e-5, "gap {separation}");
    let mid = |i: usize| {
        hair.guides[i].points[0]
            .position
            .lerp(hair.guides[i].points[1].position, 0.5)
    };
    assert!(mid(1).z > mid(0).z);
}

#[test]
fn self_contact_skips_adjacent_spans_and_resolves_a_crossed_loop() {
    let path = [-Vec3::X, Vec3::X, -Vec3::Y, Vec3::Y];
    let mut hair = groom(&[&path], 0.025);
    let mut disabled = hair.clone();
    disabled.contacts.as_mut().unwrap().self_collision = false;
    disabled.step(0.01).unwrap();
    assert_eq!(disabled.contact_stats().candidate_pairs, 0);
    hair.step(0.01).unwrap();
    assert!(hair.contact_stats().corrections > 0);
    let separation = gap(&hair, span(0, 0), span(0, 2));
    assert!(separation >= -1e-5, "gap {separation}");
    assert_eq!(hair.guides[0].points[0].position, path[0]);
}

#[test]
fn sliding_friction_is_bounded_by_the_normal_correction() {
    let a = [-Vec3::X, Vec3::X];
    let b = [-Vec3::Y, Vec3::Y].map(|v| v + 0.2 * Vec3::Z);
    let slide = |friction| {
        let mut hair = groom(&[&a, &b], 0.1);
        for point in &mut hair.guides[1].points {
            point.position += vec3(0.04, 0., -0.1);
        }
        project(
            &mut hair.guides,
            span(0, 0),
            span(1, 0),
            FiberContacts {
                friction,
                ..Default::default()
            },
            &mut ContactStats::default(),
        );
        // The closest point on A is at x = 0.04 (parameter 0.52).
        // Compare the displacement of those two material points.
        let a = span(0, 0).segment(&hair.guides);
        let b = span(1, 0).segment(&hair.guides);
        let slip = |s: Segment, t| (s.now[0].lerp(s.now[1], t) - s.old[0].lerp(s.old[1], t)).x;
        (slip(b, 0.5) - slip(a, 0.52)) as f32
    };
    for (mu, expected) in [(0., 0.04), (0.25, 0.015), (0.8, 0.)] {
        let displacement = slide(mu);
        assert!(
            (displacement - expected).abs() < 1e-6,
            "{mu} => {displacement}"
        );
    }
}

fn lock() -> Groom {
    let a = [0., 1., 2.].map(|y| vec3(-0.1, y, 0.));
    let b = [0., 0.1, 0.9, 2.].map(|y| vec3(0.1, y, 0.));
    let mut hair = groom(&[&a, &b], 0.02);
    hair.add_clump(Clump {
        guides: [0, 1],
        strength: 0.6,
        compliance: 0.,
    })
    .unwrap();
    hair
}

#[test]
fn clump_matches_uneven_rest_arcs_and_remains_optional() {
    let mut hair = lock();
    let mut free = hair.clone();
    free.clear_clumps();
    let distance = |h: &Groom| {
        h.guides[0].points[2]
            .position
            .distance(h.guides[1].points[3].position)
    };
    hair.step(0.01).unwrap();
    free.step(0.01).unwrap();
    assert!((distance(&free) - 0.2).abs() < 1e-6);
    assert!((distance(&hair) - 0.08).abs() < 0.001);
    for (a, b) in hair.roots().zip(free.roots()) {
        assert_eq!(a, b);
    }
    assert_eq!(
        hair.add_clump(Clump {
            guides: [1, 0],
            strength: 0.3,
            compliance: 0.
        }),
        Err(HairError::Clump)
    );
    assert_eq!(
        hair.add_clump(Clump {
            guides: [0, 0],
            strength: 1.,
            compliance: 0.
        }),
        Err(HairError::Clump)
    );
    assert_eq!(
        hair.add_clump(Clump {
            guides: [0, 99],
            strength: 1.,
            compliance: 0.
        }),
        Err(HairError::Clump)
    );
}

#[test]
fn random_seeks_preserve_contacts_velocity_and_controls() {
    let mut hair = lock();
    hair.contacts.as_mut().unwrap().gap = 0.06;
    hair.settings.substeps = 3;
    let mut player = Playback::new(hair, 1. / 60., |frame, settings, roots| {
        settings.drag = 4.;
        settings.wind = Vec3::X * (0.2 * frame as f32).sin();
        roots[1].position.z += 0.03 * (0.1 * frame as f32).sin();
    })
    .unwrap();
    let mut reference = Vec::new();
    for i in 0..=30 {
        let groom = player.seek(i).unwrap();
        reference.push((pose(groom), groom.contact_stats()));
        if i == 11 {
            player.checkpoint();
        }
    }
    assert!(reference.iter().any(|entry| entry.1.corrections > 0));
    for frame in [3, 25, 11, 28, 0, 30, 30, 7, 9] {
        let sampled = player.seek(frame).unwrap();
        assert_eq!(
            (pose(sampled), sampled.contact_stats()),
            reference[frame as usize]
        );
    }
}

#[test]
fn sparse_bvh_and_transactional_dense_budget() {
    let paths: Vec<_> = (0..512)
        .map(|i| [0., 1.].map(|y| vec3(i as f32, y, 0.)))
        .collect();
    let mut sparse = groom(
        &paths.iter().map(|p| p.as_slice()).collect::<Vec<_>>(),
        0.01,
    );
    sparse.settings.iterations = 1;
    sparse.step(0.01).unwrap();
    let stats = sparse.contact_stats();
    assert_eq!(stats.candidate_pairs, 0);
    assert!(stats.box_tests < 512 * 2 * 32, "{stats:?}");
    let path = [Vec3::ZERO, Vec3::Y];
    let mut dense = groom(&[&path, &path, &path], 0.01);
    dense.settings.wind = Vec3::X;
    dense.settings.drag = 10.;
    let mut good = dense.clone();
    let before = pose(&dense);
    dense.contacts.as_mut().unwrap().max_pairs = 1;
    assert_eq!(dense.step(0.01), Err(HairError::ContactBudget));
    assert_eq!(pose(&dense), before);
    dense.contacts = good.contacts;
    good.step(0.01).unwrap();
    dense.step(0.01).unwrap();
    assert_eq!(pose(&dense), pose(&good));
    assert_eq!(dense.contact_stats(), good.contact_stats());
    dense.contacts.as_mut().unwrap().friction = f32::NAN;
    assert_eq!(dense.step(0.01), Err(HairError::Contacts));
}

#[test]
fn coincident_tapered_roots_keep_their_pin_and_separate_free_ends() {
    let path = [Vec3::ZERO, Vec3::X];
    let mut hair = groom(&[&path, &path], 0.02);
    for guide in &mut hair.guides {
        guide.points[1].radius = 0.01;
    }
    let initial = pose(&hair);
    hair.step(0.01).unwrap();
    let result = pose(&hair);
    assert_eq!(result[0], Vec3::ZERO);
    assert_eq!(result[2], Vec3::ZERO);
    assert!(result[1].distance(result[3]) > 0.02);
    // Split overlap repair must not give resting fibres explosive speed.
    assert!(
        hair.guides
            .iter()
            .all(|g| g.particles[1].velocity.length() < 0.1)
    );
    hair.reset();
    assert_eq!(initial, pose(&hair));
    hair.step(0.01).unwrap();
    assert_eq!(result, pose(&hair));
}

#[test]
fn crossing_uses_previous_side() {
    let a = Segment {
        old: [-DVec3::X, DVec3::X],
        now: [-DVec3::X, DVec3::X],
        radius: [0.01; 2],
    };
    let line = [-DVec3::Y, DVec3::Y];
    let b = Segment {
        old: line.map(|v| v + DVec3::Z),
        now: line.map(|v| v - DVec3::Z),
        radius: [0.01; 2],
    };
    let (hit, normal, depth, swept) = distance::impact(&a, &b, 0.).unwrap();
    assert!(swept);
    assert!((hit.a - 0.5).abs() < 1e-9 && (hit.b - 0.5).abs() < 1e-9);
    assert_eq!(normal, -DVec3::Z);
    assert!((depth - 1.02).abs() < 1e-9);
}

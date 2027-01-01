use super::*;
use std::collections::HashMap;

fn inspect(mesh: &Mesh) {
    for &[a, b, c] in mesh.indices() {
        let [p, q, r] = [a, b, c].map(|i| mesh.positions()[i as usize]);
        let n = (q - p).cross(r - p);
        assert!(n.length_squared() > 0.);
        if let Some(ns) = mesh.normals() {
            for index in [a, b, c] {
                let normal = ns[index as usize];
                assert!((normal.length() - 1.).abs() < 1e-5);
                assert!(
                    n.dot(normal) > 0.,
                    "winding at {p:?} {q:?} {r:?} vs {normal:?}"
                );
            }
        }
    }
}

// Weld shading seams by position, including the split normals on flat caps.
fn closed(mesh: &Mesh) {
    inspect(mesh);
    let mut edges = HashMap::new();
    for tri in mesh.indices() {
        let [a, b, c] = tri.map(|i| mesh.positions()[i as usize].to_array().map(f32::to_bits));
        for edge in [(a, b), (b, c), (c, a)] {
            *edges.entry(edge).or_insert(0) += 1;
        }
    }
    for &(a, b) in edges.keys() {
        assert_eq!(
            edges.get(&(b, a)),
            Some(&1),
            "edge {:?} {:?}",
            a.map(f32::from_bits),
            b.map(f32::from_bits)
        );
    }
}

#[test]
fn primitives_have_outward_winding() {
    for m in [
        cuboid(vec3(1., 2., 3.)).unwrap(),
        cylinder(1., 3., 24).unwrap(),
        sphere(2., 12, 6).unwrap(),
    ] {
        closed(&m);
        for tri in m.indices() {
            let [p, q, r] = tri.map(|i| m.positions()[i as usize]);
            assert!(p.dot((q - p).cross(r - p)) > 0.);
        }
    }
    closed(&torus(1., 0.25, 24, 8).unwrap());
    inspect(&cyclorama(20., 5., -3., 2., 8.).unwrap());
}

#[test]
fn sphere_welds_poles_and_seam() {
    let m = sphere(1.5, 18, 9).unwrap();
    assert_eq!(m.positions().len(), 18 * 8 + 2);
    assert_eq!(m.indices().len(), 18 * 8 * 2);
    for (&p, &n) in m.positions().iter().zip(m.normals().unwrap()) {
        assert!((p - 1.5 * n).length() < 1e-5);
    }
}

#[test]
fn lathe_crease_splits_rim_and_skips_repeated_points() {
    let m = lathe_profile(&[Vec2::ZERO, Vec2::X, Vec2::X, Vec2::ONE, Vec2::Y], 10, 35.).unwrap();
    assert_eq!(m.positions().len(), 42);
    assert_eq!(m.indices().len(), 40);
    closed(&m);
}

#[test]
fn tapered_oval_carries_broad_axis_through_bend() {
    let path = [
        Section {
            center: Vec3::ZERO,
            radii: vec2(0.1, 0.036),
        },
        Section {
            center: vec3(0., 0.7, 0.),
            radii: vec2(0.13, 0.056),
        },
        Section {
            center: vec3(0., 1.1, 0.452),
            radii: vec2(0.08, 0.037),
        },
    ];
    let mesh = sweep_oval(&path, Vec3::X, 12, 6).unwrap();
    closed(&mesh);
    assert!((mesh.positions()[72].x - 0.13).abs() < 1e-5);
}

#[test]
fn loft_supports_open_strips_and_closed_extrusions() {
    let a = [Vec3::ZERO, Vec3::X];
    let b = [Vec3::Y, Vec3::Y + Vec3::X];
    let plane = loft_with(
        &[&a, &b],
        LoftOptions {
            closed_u: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(plane.indices().len(), 2);
    assert_eq!(plane.normals().unwrap(), &[Vec3::Z; 4]);
    let prism = sweep(
        &[Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y],
        &[Vec3::ZERO, Vec3::Z],
    )
    .unwrap();
    closed(&prism);
}

#[test]
fn rejects_bad_inputs_before_allocating() {
    assert!(sphere(1., u32::MAX, u32::MAX).is_err());
    assert!(torus(1., 2., 20, 8).is_err());
    assert!(lathe(&[Vec2::ZERO, Vec2::NAN], 6).is_err());
    assert!(cylinder(-1., 1., 12).is_err());
    assert!(loft(&[&[Vec3::ZERO; 3], &[Vec3::ZERO; 4]]).is_err());
    assert!(sweep(&[Vec2::ZERO, Vec2::Y, Vec2::X], &[Vec3::ZERO; 2]).is_err());
}

#[test]
fn extrudes_concave_parts_in_either_direction() {
    let mut outline = [
        Vec2::ZERO,
        vec2(3., 0.),
        vec2(3., 1.),
        Vec2::ONE,
        vec2(1., 3.),
        vec2(0., 3.),
    ];
    for _ in 0..2 {
        let mesh = extrude(&outline, 2.).unwrap();
        closed(&mesh);
        let volume: f32 = mesh
            .indices()
            .iter()
            .map(|tri| {
                let [a, b, c] = tri.map(|i| mesh.positions()[i as usize]);
                a.dot(b.cross(c)) / 6.
            })
            .sum();
        assert!((volume - 10.).abs() < 1e-5);
        outline.reverse();
    }
    assert!(extrude(&[Vec2::ZERO, Vec2::ONE, Vec2::Y, Vec2::X], 1.).is_err());
}

#[test]
fn stadium_and_circle_skip_duplicate_vertices() {
    for (width, count) in [(2., 16), (3., 18), (1., 18)] {
        let outline = rounded_rectangle(width, 2., 2., 4).unwrap();
        assert_eq!(outline.len(), count);
        closed(&extrude(&outline, 0.2).unwrap());
    }
}

fn volume(mesh: &Mesh) -> f64 {
    mesh.indices()
        .iter()
        .map(|tri| {
            let [a, b, c] = tri.map(|i| mesh.positions()[i as usize].as_dvec3());
            a.dot(b.cross(c)) / 6.
        })
        .sum()
}

fn square(center: Vec2, radius: f32) -> [Vec2; 4] {
    [Vec2::ONE, vec2(-1., 1.), -Vec2::ONE, vec2(1., -1.)].map(|v| center + radius * v)
}

#[test]
fn notched_caps_follow_the_boundary_in_arbitrary_planes() {
    // The centroid of this U lies in empty space.
    let mut path = [
        Vec2::ZERO,
        vec2(5., 0.),
        vec2(5., 4.),
        vec2(4., 4.),
        vec2(4., 1.),
        Vec2::ONE,
        vec2(1., 4.),
        vec2(0., 4.),
    ];
    let pose = glam::Quat::from_scaled_axis(vec3(0.4, 1.2, -0.4));
    let a = path.map(|p| pose * p.extend(0.));
    let b = path.map(|p| pose * p.extend(3.));
    let settings = LoftOptions {
        cap: true,
        ..Default::default()
    };
    let loft = loft_with(&[&a, &b], settings).unwrap();
    closed(&loft);
    assert!((volume(&loft) - 33.).abs() < 1e-4);
    let mut warped = b;
    warped[2] += pose * Vec3::Z * 0.2;
    assert!(loft_with(&[&a, &warped], settings).is_err());
    path.reverse();
    let swept = sweep(&path, &[Vec3::ZERO, pose * Vec3::Z * 3.]).unwrap();
    closed(&swept);
    assert!((volume(&swept) - 33.).abs() < 1e-4);
}

#[test]
fn multiple_bores_and_collinear_vertices_are_welded() {
    let mut outer = vec![
        vec2(-4., -4.),
        vec2(0., -4.),
        vec2(4., -4.),
        vec2(4., 4.),
        vec2(-4., 4.),
    ];
    outer.reverse();
    outer.push(outer[0]);
    let a = square(vec2(2., 0.), 1.);
    let b = square(vec2(-2., 0.), 0.5);
    let mesh = extrude_with_holes(&outer, &[&a, &b], 3.).unwrap();
    closed(&mesh);
    assert!((volume(&mesh) - 177.).abs() < 1e-8);
    assert_eq!(mesh.positions().len(), 26);
    assert_eq!(mesh.indices().len(), 56);
    let mut zigzag = [Vec2::ZERO, Vec2::X, Vec2::ONE, vec2(0.4, 0.5), Vec2::Y];
    for _ in 0..2 {
        let m = extrude_with_holes(&outer, &[&zigzag], 2.).unwrap();
        closed(&m);
        assert!((volume(&m) - 126.5).abs() < 1e-6);
        zigzag.reverse();
    }
}

#[test]
fn invalid_boundary_arrangements_are_rejected() {
    let outer = square(Vec2::ZERO, 4.);
    let inner = square(Vec2::ZERO, 1.);
    for (x, w) in [
        (0., 0.5),
        (1.5, 1.),
        (2., 1.),
        (3., 1.),
        (3.75, 1.),
        (6., 1.),
    ] {
        let other = square(vec2(x, 0.), w);
        assert!(
            extrude_with_holes(&outer, &[&inner, &other], 1.).is_err(),
            "{other:?}"
        );
    }
    let touching = [vec2(-4., 0.), vec2(-2., -1.), vec2(-2., 1.)];
    assert!(extrude_with_holes(&outer, &[&touching], 1.).is_err());
    let crossing = [Vec2::ZERO, vec2(2., 2.), Vec2::Y, vec2(3., 0.)];
    assert!(extrude(&crossing, 1.).is_err());
    assert!(extrude(&[Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::X], 1.).is_err());
}

#[test]
fn beveled_cutouts_have_uvs_labels_and_no_cracks() {
    let outline = rounded_rectangle(6., 4., 0.5, 8).unwrap();
    let bore = rounded_rectangle(2., 2., 1., 10).unwrap();
    for bevel_segments in [1, 2, 6, 16] {
        for hole_bevel in [None, Some(0.), Some(0.15)] {
            let opts = ExtrudeOptions {
                depth: 1.,
                bevel: 0.25,
                bevel_segments,
                hole_bevel,
                centered: false,
                ..Default::default()
            };
            let part = extrude_polygon(&outline, &[&bore], opts).unwrap();
            closed(&part);
            assert!(volume(&part) > 19. && volume(&part) < 21.);
            assert_eq!(part.bounds().0.z, 0.);
            assert_eq!(part.bounds().1.z, 1.);
            assert!(part.uvs().is_some());
            assert_eq!(part.face(0), 0);
            assert_eq!(
                part.face(part.indices().len() - 1) as usize,
                1 + outline.len() + bore.len()
            );
        }
    }
    let options = ExtrudeOptions {
        bevel: 0.3,
        ..Default::default()
    };
    let close = square(vec2(2.3, 0.), 0.35);
    assert!(extrude_polygon(&outline, &[&close], options).is_err());
    assert!(extrude_polygon(&square(Vec2::ZERO, 0.2), &[], options).is_err());
    assert!(
        extrude_polygon(
            &outline,
            &[],
            ExtrudeOptions {
                bevel: 0.51,
                ..options
            }
        )
        .is_err()
    );
    let sharp = extrude_polygon(
        &square(Vec2::ZERO, 1.),
        &[],
        ExtrudeOptions {
            bevel: 0.25,
            ..Default::default()
        },
    )
    .unwrap();
    // A 2×2 core of height 0.5 plus two square frustums of height 0.25.
    assert!((volume(&sharp) - (2. + (4. + 3. + 2.25) / 6.)).abs() < 1e-6);
}

#[test]
fn mesh_bevel_handles_rims_corners_and_reflex_edges() {
    let bracket = extrude(
        &[
            Vec2::ZERO,
            vec2(3., 0.),
            vec2(3., 1.),
            Vec2::ONE,
            vec2(1., 3.),
            vec2(0., 3.),
        ],
        1.,
    )
    .unwrap();
    for mesh in [
        cuboid(Vec3::ONE).unwrap().with_faces(vec![17; 12]).unwrap(),
        cylinder(1., 1., 32).unwrap(),
        bracket,
    ] {
        for segments in [1, 4] {
            let options = BevelOptions {
                width: 0.05,
                segments,
                ..Default::default()
            };
            let result = bevel(&mesh, options).unwrap();
            closed(&result);
            assert!(volume(&result) > 0.95 * volume(&mesh) && volume(&result) < volume(&mesh));
            if mesh.indices().len() == 12 {
                assert_eq!(result.face(0), 17);
                if segments == 1 {
                    assert_eq!(result.indices().len(), 44);
                }
            }
        }
    }
    let open = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]]).unwrap();
    assert!(bevel(&open, BevelOptions::default()).is_err());
    let oversized = BevelOptions {
        width: 0.6,
        ..Default::default()
    };
    assert!(bevel(&cuboid(Vec3::ONE).unwrap(), oversized).is_err());
}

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
        assert_eq!(edges.get(&(b, a)), Some(&1));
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

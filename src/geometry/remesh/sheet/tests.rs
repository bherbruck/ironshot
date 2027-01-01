use super::*;
use crate::{
    Instance, Material, clearance,
    geometry::{cuboid, remesh, validate_solid},
};
use glam::{vec2, vec3};

fn settings() -> RemeshOptions {
    RemeshOptions {
        iterations: 6,
        ..Default::default()
    }
}

fn topology(mesh: &Mesh) -> Vec<(usize, i64)> {
    signature(mesh)
        .unwrap()
        .into_iter()
        .map(|c| (c.loops, c.euler))
        .collect()
}

fn boundary(mesh: &Mesh) -> Vec<[Vec3; 2]> {
    let surface = Surface::welded(mesh);
    Topology::new(&surface)
        .unwrap()
        .boundary
        .into_iter()
        .map(|(e, _)| e.map(|i| surface.points[i].as_vec3()))
        .collect()
}

fn area(mesh: &Mesh) -> f64 {
    mesh.indices()
        .iter()
        .map(|t| {
            let [p, q, r] = t.map(|i| mesh.positions()[i as usize].as_dvec3());
            (q - p).cross(r - p).length() * 0.5
        })
        .sum()
}

#[test]
fn single_triangle_only_pays_for_one_child_per_boundary_split() {
    let triangle = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]]).unwrap();
    assert!(validate_solid(&triangle).is_err());
    assert!(remesh(&triangle, 0.65, settings()).is_err());
    let options = RemeshOptions {
        iterations: 1,
        max_triangles: 4,
        ..settings()
    };
    let out = remesh_sheet(&triangle, 0.65, options).unwrap();
    assert_eq!(out.stats.splits, 3);
    assert_eq!(out.mesh.indices().len(), 4);
    assert_eq!(boundary(&out.mesh).len(), 6);
    assert_eq!(topology(&out.mesh), [(1, 1)]);
    assert_eq!(area(&out.mesh), 0.5);
    assert!(
        remesh_sheet(
            &triangle,
            0.65,
            RemeshOptions {
                max_triangles: 3,
                ..options
            }
        )
        .is_err()
    );
}

fn frame() -> Mesh {
    let mut points = Vec::new();
    let mut faces = Vec::new();
    for r in [4., 1.] {
        points.extend([
            vec3(-r, -r, 0.),
            vec3(r, -r, 0.),
            vec3(r, r, 0.),
            vec3(-r, r, 0.),
        ]);
    }
    for a in 0..4 {
        let b = (a + 1) % 4;
        faces.extend([[a, b, b + 4], [a, b + 4, a + 4]]);
    }
    Mesh::new(points, faces)
        .unwrap()
        .with_faces(vec![31; 8])
        .unwrap()
}

#[test]
fn adaptive_trimmed_panel_preserves_cutout_area_orientation_and_corners() {
    let sheet = frame();
    let build = || {
        remesh_sheet_adaptive(&sheet, settings(), |p| if p.x < -1. { 0.28 } else { 0.9 }).unwrap()
    };
    let result = build();
    let out = &result.mesh;
    assert_eq!(topology(out), [(2, 0)]);
    assert!(validate_solid(out).is_err());
    assert!(result.stats.sampled_deviation < 1e-6);
    assert!(result.stats.flips > 0 && result.stats.collapses > 0);
    assert!((area(out) - 60.).abs() < 1e-6);
    let mut length = [0.; 2];
    for [a, b] in boundary(out) {
        let r = (0.5 * (a + b)).abs().max_element();
        let inner = r == 1.;
        assert!(inner || r == 4.);
        assert_eq!(a.cross(b).z < 0., inner);
        length[usize::from(inner)] += a.distance(b);
    }
    assert_eq!(length, [32., 8.]);
    for p in sheet.positions() {
        assert!(out.positions().contains(p));
    }
    assert!(out.face_labels().unwrap().iter().all(|&label| label == 31));
    let median = |sign: f32| {
        let mut values = Vec::new();
        for tri in out.indices() {
            let [a, b, c] = tri.map(|i| out.positions()[i as usize]);
            if (a + b + c).x * sign > 6. {
                values.extend([a.distance(b), b.distance(c), c.distance(a)]);
            }
        }
        values.sort_unstable_by(f32::total_cmp);
        values[values.len() / 2]
    };
    assert!(median(-1.) * 2. < median(1.));
    let other = build();
    assert_eq!(out.positions(), other.mesh.positions());
    assert_eq!(out.indices(), other.mesh.indices());
}

#[test]
fn fixed_segmentation_keeps_every_directed_trim_edge_for_stitching() {
    let sheet = frame();
    let before = boundary(&sheet);
    let options = RemeshOptions {
        split_boundary_edges: false,
        max_deviation: Some(1e-5),
        ..settings()
    };
    let result = remesh_sheet(&sheet, 0.6, options).unwrap();
    let after = boundary(&result.mesh);
    assert_eq!(before.len(), after.len());
    assert!(before.iter().all(|e| after.contains(e)));
    assert_eq!(topology(&result.mesh), [(2, 0)]);
    assert!(result.mesh.indices().len() > sheet.indices().len());
    assert!((area(&result.mesh) - 60.).abs() < 1e-6);
}

fn flange(charts: bool) -> Mesh {
    let p = vec3(0., -1., 0.);
    let q = vec3(0., 1., 0.);
    let mut points = vec![
        p - Vec3::X * 2.,
        p,
        q,
        q - Vec3::X * 2.,
        p + Vec3::Z * 2.,
        q + Vec3::Z * 2.,
    ];
    let (a, b) = if charts {
        points.extend([p, q]);
        (6, 7)
    } else {
        (1, 2)
    };
    let indices = vec![[0, 1, 2], [0, 2, 3], [a, 4, 5], [a, 5, b]];
    let mut mesh = Mesh::new(points, indices).unwrap();
    if charts {
        let uv = mesh
            .positions()
            .iter()
            .enumerate()
            .map(|(i, p)| vec2(if i >= 4 { 5. + p.z } else { p.x }, p.y))
            .collect();
        let n = [Vec3::Z; 4].into_iter().chain([Vec3::NEG_X; 4]).collect();
        mesh = mesh
            .with_uvs(uv)
            .unwrap()
            .with_normals(n)
            .unwrap()
            .with_faces(vec![7, 7, 17, 17])
            .unwrap();
    }
    mesh
}

#[test]
fn folded_flange_pins_the_crease_and_interpolates_each_uv_chart_independently() {
    for charts in [false, true] {
        let source = flange(charts);
        let options = RemeshOptions {
            crease_degrees: if charts { 180. } else { 45. },
            ..settings()
        };
        let result = remesh_sheet(&source, 0.27, options).unwrap();
        let out = &result.mesh;
        assert_eq!(topology(out), [(1, 1)]);
        assert!((area(out) - 8.).abs() < 1e-6);
        assert!(result.stats.sampled_deviation < 1e-6);
        let hinge = out
            .positions()
            .iter()
            .filter(|p| p.x == 0. && p.z == 0.)
            .count();
        assert!(hinge >= 9);
        for (i, tri) in out.indices().iter().enumerate() {
            let pts = tri.map(|j| out.positions()[j as usize]);
            let right = pts.iter().all(|p| p.x == 0.);
            assert!(right || pts.iter().all(|p| p.z == 0.));
            if charts {
                assert_eq!(out.face_labels().unwrap()[i], if right { 17 } else { 7 });
                for &index in tri {
                    let j = index as usize;
                    let p = out.positions()[j];
                    let uv = vec2(if right { 5. + p.z } else { p.x }, p.y);
                    assert!(out.uvs().unwrap()[j].abs_diff_eq(uv, 1e-6));
                    assert_eq!(
                        out.normals().unwrap()[j],
                        if right { Vec3::NEG_X } else { Vec3::Z }
                    );
                }
            }
        }
    }
}

#[test]
fn cylindrical_patch_projects_even_after_coarsening() {
    let mut points = Vec::new();
    let mut normals = Vec::new();
    let mut faces = Vec::new();
    for j in 0..=16 {
        for i in 0..=24 {
            let angle = (i as f32 / 12. - 1.) * std::f32::consts::FRAC_PI_3;
            let (s, c) = angle.sin_cos();
            points.push(vec3(s, j as f32 / 8. - 1., c));
            normals.push(vec3(s, 0., c));
            if j < 16 && i < 24 {
                let a = j * 25 + i;
                faces.extend([[a, a + 1, a + 26], [a, a + 26, a + 25]]);
            }
        }
    }
    let source = Mesh::new(points, faces)
        .unwrap()
        .with_normals(normals)
        .unwrap();
    let reference =
        clearance::Surface::new(&Instance::new(source.clone(), Material::default())).unwrap();
    let result = remesh_sheet(&source, 0.25, settings()).unwrap();
    let out = &result.mesh;
    assert_eq!(topology(out), [(1, 1)]);
    assert_eq!(boundary(out).len(), 80);
    assert!(out.indices().len() < source.indices().len() * 3 / 4);
    assert!(result.stats.sampled_deviation < 0.04);
    assert!((area(&source) - area(out)).abs() / area(&source) < 0.02);
    for (&p, &n) in out.positions().iter().zip(out.normals().unwrap()) {
        assert!(reference.distance(p).unwrap().abs() < 1e-6);
        assert!(n.dot(p) > 0.99);
    }
}

#[test]
fn a_periodic_uv_seam_does_not_become_a_crack_in_an_open_tube() {
    let mut points = Vec::new();
    let mut uvs = Vec::new();
    let mut faces = Vec::new();
    for row in 0..=2 {
        for col in 0..=24 {
            // Imported charts often have two attribute vertices per
            // geometric point along the longitudinal texture seam.
            let angle = std::f32::consts::TAU * (col % 24) as f32 / 24.;
            let (s, c) = angle.sin_cos();
            points.push(vec3(s, row as f32 - 1., c));
            uvs.push(vec2(col as f32 / 24., row as f32 * 0.5));
            if row < 2 && col < 24 {
                let a = row * 25 + col;
                faces.extend([[a, a + 1, a + 26], [a, a + 26, a + 25]]);
            }
        }
    }
    let source = Mesh::new(points, faces).unwrap().with_uvs(uvs).unwrap();
    let out = remesh_sheet(&source, 0.23, settings()).unwrap().mesh;
    assert_eq!(topology(&out), [(2, 0)]);
    let uv = out.uvs().unwrap();
    let seam = |u| {
        let mut y = Vec::new();
        for (p, t) in out.positions().iter().zip(uv) {
            if t.x == u {
                assert_eq!((p.x, p.z), (0., 1.));
                y.push(p.y);
            }
        }
        y.sort_unstable_by(f32::total_cmp);
        y
    };
    let left = seam(0.);
    assert!(left.len() >= 9);
    assert_eq!(left, seam(1.));
    for face in out.indices() {
        let [a, b, c] = face.map(|i| uv[i as usize].x);
        assert!(a.max(b).max(c) - a.min(b).min(c) < 0.2);
    }
}

#[test]
fn disjoint_sheet_and_closed_component_can_share_one_imported_mesh() {
    let cube = cuboid(Vec3::ONE).unwrap();
    let mut points = cube.positions().to_vec();
    points.extend([Vec3::X, Vec3::X + Vec3::Y, Vec3::X + Vec3::Z]);
    let mut triangles = cube.indices().to_vec();
    triangles.push([8, 9, 10]);
    let source = Mesh::new(points, triangles).unwrap();
    let out = remesh_sheet(&source, 0.2, settings()).unwrap();
    assert_eq!(topology(&out.mesh), [(0, 2), (1, 1)]);
    assert!((area(&out.mesh) - 6.5).abs() < 1e-6);
}

#[test]
fn sheet_validator_rejects_bad_links_crossings_and_t_junctions() {
    let [o, x, y, z] = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
    let bad = [
        // Collinear triangle.
        (vec![o, x, 2. * x], vec![[0, 1, 2]]),
        // Pinched boundary loops.
        (vec![o, x, y, -x, -y], vec![[0, 1, 2], [0, 3, 4]]),
        // A closed vertex fan and an open fan touching at just one point.
        (
            vec![o, x, y, z, -x, -y],
            vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3], [0, 4, 5]],
        ),
        // Two closed fans incident at the same point.
        (
            vec![o, x, y, z, -x, -y, -z],
            vec![
                [0, 2, 1],
                [0, 1, 3],
                [0, 3, 2],
                [1, 2, 3],
                [0, 5, 4],
                [0, 4, 6],
                [0, 6, 5],
                [4, 5, 6],
            ],
        ),
        // Same direction on the common edge.
        (vec![o, x, y, -y], vec![[0, 1, 2], [0, 1, 3]]),
        // Three incident faces.
        (vec![o, x, y, -y, z], vec![[0, 1, 2], [1, 0, 3], [0, 1, 4]]),
        // T-junction and transverse intersection.
        (
            vec![o, x, y, 0.5 * x, -y, x - y],
            vec![[0, 1, 2], [3, 4, 5]],
        ),
        (
            vec![o, x, y, 0.5 * x - z, 0.5 * x + z, 0.5 * y],
            vec![[0, 1, 2], [3, 4, 5]],
        ),
    ];
    for (i, (p, t)) in bad.into_iter().enumerate() {
        let mesh = Mesh::new(p, t).unwrap();
        assert!(validate_sheet(&mesh).is_err(), "case {i}");
        assert!(remesh_sheet(&mesh, 0.3, settings()).is_err(), "case {i}");
    }
}

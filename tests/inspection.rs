use ironshot::{
    Mesh,
    geometry::{
        InspectionOptions, IntersectionKind, MeshInspection, cuboid, inspect_mesh, torus,
        validate_sheet,
    },
    glam::{Vec3, vec3},
};

fn inspect(m: &Mesh) -> MeshInspection {
    inspect_mesh(m, Default::default()).unwrap()
}

fn join(pieces: &[(Mesh, Vec3, bool)]) -> Mesh {
    let mut points = Vec::new();
    let mut triangles = Vec::new();
    for (mesh, translation, flip) in pieces {
        let offset = points.len() as u32;
        points.extend(mesh.positions().iter().map(|p| *p + *translation));
        for &tri in mesh.indices() {
            let mut face = tri.map(|i| i + offset);
            if *flip {
                face.swap(0, 1);
            }
            triangles.push(face);
        }
    }
    Mesh::new(points, triangles).unwrap()
}

fn cube(side: f32) -> Mesh {
    cuboid(Vec3::splat(side)).unwrap()
}

#[test]
fn exact_weld_recovers_triangle_soup_and_optional_radius_stitches_a_crack() {
    let source = cube(2.);
    let mut points: Vec<_> = source
        .indices()
        .iter()
        .flat_map(|tri| tri.map(|i| source.positions()[i as usize]))
        .collect();
    let faces: Vec<_> = (0..12).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
    let soup = Mesh::new(points.clone(), faces.clone()).unwrap();
    let report = inspect(&soup);
    assert!(report.is_printable());
    assert_eq!((report.input_vertices, report.welded_vertices), (36, 8));
    assert_eq!((report.triangles, report.edges), (12, 18));
    assert_eq!((report.area, report.signed_volume), (24., 8.));
    assert_eq!(report.shells[0].euler_characteristic, 2);
    assert_eq!(report.shells[0].genus, Some(0));
    points[35] += Vec3::X * 0.0001;
    let cracked = Mesh::new(points, faces).unwrap();
    assert!(!inspect(&cracked).is_watertight());
    let stitched = inspect_mesh(
        &cracked,
        InspectionOptions {
            weld_tolerance: 0.001,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(stitched.is_printable());
    assert!((stitched.max_weld_distance - 0.0001).abs() < 1e-6);
    assert_eq!(stitched.signed_volume, 8.);
    assert_eq!(cracked.positions().len(), 36);
}

#[test]
fn cavities_alternate_orientation_even_when_the_ray_hits_a_face_diagonal() {
    let nested = |reverse| {
        join(&[
            (cube(6.), Vec3::ZERO, reverse),
            (cube(10.), Vec3::ZERO, false),
            (cube(2.), Vec3::ZERO, false),
        ])
    };
    let ok = inspect(&nested(true));
    assert!(ok.is_printable(), "{ok:?}");
    assert_eq!(
        ok.shells
            .iter()
            .map(|s| s.nesting_depth)
            .collect::<Vec<_>>(),
        [Some(1), Some(0), Some(2)]
    );
    assert_eq!(ok.signed_volume, 792.);
    let filled = inspect(&nested(false));
    assert_eq!(filled.inverted_shells, 1);
    assert!(filled.shells[0].inverted);
    assert!(!filled.is_printable());
    let reversed = inspect(&join(&[(cube(4.), Vec3::ZERO, true)]));
    assert_eq!(reversed.inverted_shells, 1);
    assert_eq!(reversed.signed_volume, -64.);
    assert!(reversed.is_watertight());
}

#[test]
fn torus_hole_does_not_contain_a_shell_even_when_its_box_does() {
    let m = join(&[
        (torus(3., 1., 48, 20).unwrap(), Vec3::ZERO, false),
        (cube(1.), Vec3::ZERO, false),
    ]);
    let report = inspect(&m);
    assert!(report.is_printable());
    assert_eq!(report.shells[0].genus, Some(1));
    assert_eq!(report.shells[1].nesting_depth, Some(0));
}

#[test]
fn one_reversed_facet_is_fixable_but_a_mobius_band_is_not_orientable() {
    let source = cube(1.);
    let mut faces = source.indices().to_vec();
    faces[1].swap(0, 1);
    let report = inspect(&Mesh::new(source.positions().to_vec(), faces).unwrap());
    assert!(report.is_watertight());
    assert!(report.shells[0].orientable);
    assert_eq!(report.inconsistent_edges, 3);
    assert!(!report.is_printable());
    let mut p = Vec::new();
    let mut t = Vec::new();
    for i in 0..24 {
        let theta = std::f32::consts::TAU * i as f32 / 24.;
        for w in [-0.25, 0.25] {
            let r = 2. + w * (theta * 0.5).cos();
            p.push(vec3(
                r * theta.cos(),
                r * theta.sin(),
                w * (theta * 0.5).sin(),
            ));
        }
        let a = 2 * i;
        let [c, d] = if i == 23 { [1, 0] } else { [a + 2, a + 3] };
        t.extend([[a, c, a + 1], [c, d, a + 1]]);
    }
    let band = inspect(&Mesh::new(p, t).unwrap());
    assert!(band.is_manifold());
    assert_eq!(band.self_intersections, 0);
    assert_eq!((band.boundary_edges, band.boundary_loops), (48, 1));
    assert!(!band.shells[0].orientable);
    assert_eq!(band.shells[0].genus, None);
    assert_eq!(band.shells[0].euler_characteristic, 0);
}

#[test]
fn detects_disconnected_vertex_fans_and_overused_edges_separately() {
    let report = inspect(&join(&[
        (cube(1.), Vec3::ZERO, false),
        (cube(1.), Vec3::ONE, false),
    ]));
    assert_eq!(report.non_manifold_vertices, 1);
    assert_eq!(report.non_manifold_edges, 0);
    assert_eq!(report.shells.len(), 2);
    assert!(!report.is_manifold());
    let three = Mesh::new(
        vec![Vec3::ZERO, Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z],
        vec![[0, 1, 2], [1, 0, 3], [0, 1, 4]],
    )
    .unwrap();
    let report = inspect(&three);
    assert_eq!(report.examples.non_manifold_edges, [[0, 1]]);
    assert_eq!(report.non_manifold_vertices, 2);
    assert_eq!(report.boundary_edges, 6);
    assert_eq!(report.boundary_loops, 0);
    assert!(!report.is_manifold());
}

fn pair(b: [Vec3; 3]) -> Mesh {
    let mut p = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
    p.extend(b);
    Mesh::new(p, vec![[0, 1, 2], [3, 4, 5]]).unwrap()
}
#[test]
fn adaptive_predicates_distinguish_near_misses_contacts_and_overlap() {
    let [o, x, y, z] = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
    let tiny = z * 1e-30;
    for b in [
        [o, x, -y],
        [o, x, y + tiny],
        [o, -x, -y],
        [x + y, x + 0.5 * y, y + 0.5 * x],
        [o + tiny, x + tiny, y + tiny],
    ] {
        assert_eq!(inspect(&pair(b)).self_intersections, 0, "{b:?}");
    }
    for b in [
        [o, x, y * 0.1],
        [0.2 * x + 0.2 * y, 0.4 * x + 0.2 * y, 0.2 * x + 0.4 * y],
        [o, x * 0.35, y * 0.35],
        [o, x, y],
    ] {
        let report = inspect(&pair(b));
        assert_eq!(report.self_intersections, 1);
        assert_eq!(report.coplanar_overlaps, 1);
        assert_eq!(
            report.examples.self_intersections[0].kind,
            IntersectionKind::CoplanarOverlap
        );
    }
    let tj = pair([x * 0.5, -y, x - y]);
    assert_eq!(inspect(&tj).coplanar_contacts, 1);
    assert!(validate_sheet(&tj).is_err());
    for b in [
        [o, 0.25 * x + 0.25 * y + tiny, 0.25 * x + 0.25 * y - tiny],
        [0.5 * x + tiny, 0.5 * x - tiny, 0.5 * y],
        [x * 0.25, y * 0.25, z],
    ] {
        let report = inspect(&pair(b));
        assert_eq!(report.self_intersections, 1, "{b:?}");
        assert_eq!(
            report.examples.self_intersections[0].kind,
            IntersectionKind::NonCoplanar
        );
    }
}

#[test]
fn translation_and_unit_changes_preserve_closed_volume() {
    for (side, origin) in [
        (256., Vec3::splat(1e8)),
        (1e-26, Vec3::ZERO),
        (1e26, Vec3::ZERO),
    ] {
        let mesh = join(&[(cube(side), origin, false)]);
        let r = inspect(&mesh);
        assert!(r.is_printable(), "{r:?}");
        assert!((r.signed_volume / f64::from(side).powi(3) - 1.).abs() < 1e-12);
    }
}

#[test]
fn samples_are_truncated_but_incomplete_checks_fail() {
    let bad = Mesh::new(
        vec![Vec3::ZERO, Vec3::X, Vec3::Y],
        vec![[0, 1, 2], [2, 1, 0], [0, 1, 2], [0, 0, 1], [0, 1, 1]],
    )
    .unwrap();
    let opts = InspectionOptions {
        max_examples: 1,
        ..Default::default()
    };
    let r = inspect_mesh(&bad, opts).unwrap();
    assert_eq!(
        (r.degenerate_faces, r.duplicate_faces, r.self_intersections),
        (2, 2, 3)
    );
    assert_eq!(r.examples.degenerate_faces.len(), 1);
    assert_eq!(r.examples.duplicate_faces.len(), 1);
    assert_eq!(r.examples.self_intersections.len(), 1);
    assert!(!r.is_printable());
    for limit in [
        InspectionOptions {
            max_pair_checks: 1,
            ..opts
        },
        InspectionOptions {
            max_vertices: 2,
            ..opts
        },
        InspectionOptions {
            max_triangles: 4,
            ..opts
        },
        InspectionOptions {
            max_shells: 0,
            ..opts
        },
        InspectionOptions {
            weld_tolerance: f64::NAN,
            ..opts
        },
        InspectionOptions {
            weld_tolerance: -1.,
            ..opts
        },
    ] {
        assert!(inspect_mesh(&bad, limit).is_err());
    }
}

#[test]
fn plane_grid_broad_phase_limits_overlap_tests() {
    let n = 80;
    let mut points = Vec::new();
    let mut faces = Vec::new();
    for y in 0..=n {
        for x in 0..=n {
            points.push(vec3(x as f32, y as f32, 0.));
            if x < n && y < n {
                let a = y * (n + 1) + x;
                faces.extend([[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]);
            }
        }
    }
    let r = inspect(&Mesh::new(points, faces).unwrap());
    assert_eq!(
        (r.triangles, r.boundary_edges, r.boundary_loops),
        (12800, 320, 1)
    );
    assert!(r.is_manifold());
    assert_eq!((r.area, r.self_intersections), (6400., 0));
    assert!(r.pair_checks < 12 * r.triangles);
}

#[test]
fn crossing_shells_are_topological_manifolds_with_no_valid_containment() {
    let model = join(&[
        (cube(2.), Vec3::ZERO, false),
        (cube(2.), vec3(1., 0.4, 0.6), false),
    ]);
    let report = inspect(&model);
    assert!(report.is_manifold());
    assert_eq!(report.boundary_edges, 0);
    assert!(report.self_intersections > 0);
    assert!(!report.is_watertight());
    assert_eq!(report.shells.len(), 2);
    for s in &report.shells {
        assert_eq!(s.self_intersections, report.self_intersections);
        assert_eq!(s.nesting_depth, None);
    }
}

#[test]
fn tolerant_weld_does_not_expand_through_chains() {
    let m = Mesh::new(
        vec![Vec3::ZERO, Vec3::X, Vec3::X * 2., Vec3::Y * 3.],
        vec![[0, 1, 3], [1, 2, 3]],
    )
    .unwrap();
    let options = InspectionOptions {
        weld_tolerance: 1.,
        ..Default::default()
    };
    let report = inspect_mesh(&m, options).unwrap();
    assert_eq!(report.welded_vertices, 3);
    assert_eq!(report.max_weld_distance, 1.);
    assert_eq!(report.examples.degenerate_faces, [0]);
    assert_eq!(report.boundary_edges, 3);
    assert!(
        inspect_mesh(
            &m,
            InspectionOptions {
                max_pair_checks: 1,
                ..options
            }
        )
        .is_err()
    );
}

mod walls {
    use super::*;
    use ironshot::geometry::{WallInspection, WallOptions, inspect_mesh_with_walls, sphere};
    use ironshot::glam::{DVec3, Quat};

    fn measure(m: &Mesh, min_wall: f64) -> WallInspection {
        let (r, w) =
            inspect_mesh_with_walls(m, InspectionOptions::default(), WallOptions::new(min_wall))
                .unwrap();
        assert!(r.is_printable(), "{r:?}");
        let w = w.unwrap();
        assert_eq!(w.unresolved_samples, 0, "{w:?}");
        w
    }

    #[test]
    fn planar_faces_measure_full_thickness_and_keep_diagnostic_indices() {
        let plate = cuboid(vec3(3., 4., 1.)).unwrap();
        let exact = measure(&plate, 1.);
        assert!(exact.passes());
        assert_eq!(exact.samples, 48);
        assert_eq!(exact.minimum.unwrap().thickness, 1.);
        let options = InspectionOptions {
            max_examples: 2,
            ..Default::default()
        };
        let walls = WallOptions {
            max_spacing: Some(1.),
            ..WallOptions::new(1.25)
        };
        let (r, w) = inspect_mesh_with_walls(&plate, options, walls).unwrap();
        let w = w.unwrap();
        assert!(r.is_printable());
        assert!(!w.passes());
        // Longest edges 5, sqrt(10), sqrt(17). Four triangles per direction.
        assert_eq!(w.samples, 4 * (25 + 16 + 25));
        assert_eq!((w.thin_samples, w.thin_triangles), (100, 4));
        assert_eq!(w.thin_area_estimate, 24.);
        assert_eq!(w.examples.len(), 2);
        for s in w.examples {
            let p = DVec3::from_array(s.point);
            let q = DVec3::from_array(s.opposite_point);
            assert_eq!(p.distance(q), 1.);
            assert_eq!(p.z, -q.z);
            for (face, point) in [(s.triangle, p), (s.opposite_triangle, q)] {
                for index in plate.indices()[face] {
                    assert_eq!(plate.positions()[index as usize].z as f64, point.z);
                }
            }
        }
    }

    #[test]
    fn probes_stop_at_cavities_and_ignore_air_gaps_between_solids() {
        let hollow = join(&[
            (cube(10.), Vec3::ZERO, false),
            (cube(8.), Vec3::X * 0.75, true),
        ]);
        let w = measure(&hollow, 0.5);
        assert_eq!(w.minimum.unwrap().thickness, 0.25);
        assert_eq!((w.thin_samples, w.thin_triangles), (16, 4));
        for s in w.examples {
            assert_ne!(s.triangle / 12, s.opposite_triangle / 12);
            assert_eq!(s.thickness, 0.25);
        }
        let gapped = join(&[
            (cube(1.), Vec3::ZERO, false),
            (cube(1.), Vec3::X * 1.001, false),
        ]);
        let w = measure(&gapped, 0.99);
        assert!(w.passes());
        assert!((w.minimum.unwrap().thickness - 1.).abs() < 1e-6);
    }

    #[test]
    fn oblique_and_extreme_scale_chords_do_not_need_a_ray_bias() {
        let rot = Quat::from_rotation_x(0.67) * Quat::from_rotation_z(-0.23);
        for extent in [1e-24, 1., 1e24] {
            let plate = cuboid(vec3(5., 2., 0.125) * extent).unwrap();
            let points = plate
                .positions()
                .iter()
                .map(|&p| rot * p + extent * Vec3::splat(2.))
                .collect();
            let rotated = Mesh::new(points, plate.indices().to_vec()).unwrap();
            let w = measure(&rotated, f64::from(extent) * 0.2);
            assert!((w.minimum.unwrap().thickness / f64::from(extent) - 0.125).abs() < 1e-6);
            assert_eq!(w.thin_samples, 16);
        }
        let translated = join(&[(
            cuboid(vec3(256., 64., 16.)).unwrap(),
            Vec3::splat(1e8),
            false,
        )]);
        assert_eq!(measure(&translated, 17.).minimum.unwrap().thickness, 16.);
        let foil = cuboid(vec3(1., 2., 1e-30)).unwrap();
        assert_eq!(
            measure(&foil, 1e-29).minimum.unwrap().thickness,
            f64::from(1e-30f32)
        );
    }

    #[test]
    fn stacked_parts_prune_farther_shells_for_rays_in_both_directions() {
        let parts = (0..256)
            .map(|i| (cube(1.), Vec3::Z * (i as f32 * 2.), false))
            .collect::<Vec<_>>();
        let w = measure(&join(&parts), 1.);
        assert!(w.passes());
        assert_eq!(w.samples, 256 * 48);
        assert!(w.ray_checks < w.samples * 8, "{w:?}");
    }

    #[test]
    fn wall_probes_follow_welded_geometry_across_a_split_seam() {
        let source = cuboid(vec3(3., 4., 1.)).unwrap();
        let mut points = source.positions().to_vec();
        let mut faces = source.indices().to_vec();
        let index = faces[0][0] as usize;
        faces[0][0] = points.len() as u32;
        points.push(points[index] + Vec3::Z * 0.01);
        let cracked = Mesh::new(points, faces).unwrap();
        let criteria = WallOptions::new(1.);
        let (_, skipped) = inspect_mesh_with_walls(&cracked, Default::default(), criteria).unwrap();
        assert!(skipped.is_none());
        let settings = InspectionOptions {
            weld_tolerance: 0.02,
            ..Default::default()
        };
        let (_, walls) = inspect_mesh_with_walls(&cracked, settings, criteria).unwrap();
        let w = walls.unwrap();
        assert!(w.passes());
        assert_eq!(w.minimum.unwrap().thickness, 1.);
    }

    #[test]
    fn tessellated_sphere_approaches_diameter_and_prunes_the_search() {
        let s = sphere(2., 64, 32).unwrap();
        let w = measure(&s, 3.97);
        assert!(w.passes(), "{w:?}");
        assert!(w.minimum.unwrap().thickness < 4.);
        assert!(w.ray_checks < 50 * w.samples);
    }

    #[test]
    fn invalid_surfaces_skip_sampling_and_exhausted_budgets_fail() {
        let open = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]]).unwrap();
        let opts = WallOptions::new(0.1);
        let (r, w) = inspect_mesh_with_walls(&open, Default::default(), opts).unwrap();
        assert_eq!(r.boundary_edges, 3);
        assert!(w.is_none());
        let solid = cube(1.);
        for bad in [
            WallOptions::new(0.),
            WallOptions::new(f64::NAN),
            WallOptions {
                max_spacing: Some(-1.),
                ..opts
            },
            WallOptions {
                max_spacing: Some(f64::MIN_POSITIVE),
                ..opts
            },
            WallOptions {
                max_samples: 47,
                ..opts
            },
        ] {
            assert!(inspect_mesh_with_walls(&solid, Default::default(), bad).is_err());
        }
        let budget = InspectionOptions {
            max_pair_checks: inspect(&solid).pair_checks,
            ..Default::default()
        };
        let dense = WallOptions {
            max_spacing: Some(0.25),
            ..opts
        };
        let err = inspect_mesh_with_walls(&solid, budget, dense).unwrap_err();
        assert!(err.to_string().contains("wall ray"), "{err}");
    }
}

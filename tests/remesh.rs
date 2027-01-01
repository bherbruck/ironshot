use ironshot::{
    Instance, Material, Mesh,
    clearance::Surface,
    geometry::{RemeshOptions, cuboid, remesh, remesh_adaptive, sphere, torus, validate_solid},
    glam::{Vec2, Vec3, vec3},
};

fn settings() -> RemeshOptions {
    RemeshOptions {
        iterations: 7,
        ..Default::default()
    }
}

fn quality_and_volume(mesh: &Mesh) -> (f64, f64) {
    let mut sum = 0.;
    let mut volume = 0.;
    for tri in mesh.indices() {
        let [a, b, c] = tri.map(|i| mesh.positions()[i as usize].as_dvec3());
        let n = (b - a).cross(c - a);
        let squared = a.distance_squared(b) + b.distance_squared(c) + c.distance_squared(a);
        sum += 12f64.sqrt() * n.length() / squared;
        volume += a.dot(n) / 6.;
    }
    (sum / mesh.indices().len() as f64, volume)
}

#[test]
fn creased_box_improves_element_shape_without_changing_its_extent() {
    let source = cuboid(vec3(6., 3., 1.)).unwrap();
    let result = remesh(&source, 0.5, settings()).unwrap();
    validate_solid(&result.mesh).unwrap();
    let (before, volume) = quality_and_volume(&source);
    let (after, new_volume) = quality_and_volume(&result.mesh);
    assert!(before < 0.5 && after > 0.88);
    assert!((volume - new_volume).abs() < 1e-8);
    assert!(result.stats.sampled_deviation < 1e-6);
    assert!(result.stats.splits > 0 && result.stats.flips > 0);
    assert_eq!(source.bounds(), result.mesh.bounds());
    for p in source.positions() {
        assert!(result.mesh.positions().contains(p));
    }
    assert!(result.mesh.face_labels().is_none());
}

#[test]
fn simplification_projects_onto_the_original_facets_and_keeps_topology() {
    let source = sphere(1., 36, 18).unwrap();
    let original = Surface::new(&Instance::new(source.clone(), Material::default())).unwrap();
    let result = remesh(&source, 0.23, settings()).unwrap();
    let out = &result.mesh;
    let (before, v0) = quality_and_volume(&source);
    let (after, v1) = quality_and_volume(out);
    assert!(after > before + 0.2);
    assert!((v0 - v1).abs() / v0 < 0.03);
    assert!(out.indices().len() * 2 < source.indices().len());
    assert_eq!(out.positions().len() * 2, out.indices().len() + 4);
    assert!(result.stats.collapses > 0 && result.stats.relaxed_vertices > 0);
    assert!(result.stats.sampled_deviation < 0.025);
    // Independent distance queries check every vertex against the polygonal
    // source. Projecting onto an ideal sphere would violate this bound.
    for (&p, &n) in out.positions().iter().zip(out.normals().unwrap()) {
        assert!(original.distance(p).unwrap().abs() < 1e-6);
        assert!(n.is_normalized() && n.dot(p) > 0.96);
    }
    let ring = torus(3., 1., 48, 20).unwrap();
    let result = remesh(&ring, 0.47, settings()).unwrap();
    assert_eq!(
        result.mesh.positions().len() * 2,
        result.mesh.indices().len()
    );
    assert!(result.stats.sampled_deviation < 0.065);
    validate_solid(&result.mesh).unwrap();
}

#[test]
fn local_target_concentrates_detail_and_repeats_exactly() {
    let source = cuboid(vec3(6., 3., 1.)).unwrap();
    let build =
        || remesh_adaptive(&source, settings(), |p| if p.x < -1. { 0.18 } else { 0.65 }).unwrap();
    let result = build();
    let out = &result.mesh;
    let median = |sign: f32| {
        let mut lengths = Vec::new();
        for tri in out.indices() {
            let [a, b, c] = tri.map(|i| out.positions()[i as usize]);
            if sign * (a + b + c).x > 3. {
                lengths.extend([a.distance(b), b.distance(c), c.distance(a)]);
            }
        }
        lengths.sort_unstable_by(f32::total_cmp);
        lengths[lengths.len() / 2]
    };
    assert!(median(-1.) * 2.5 < median(1.));
    let again = build().mesh;
    assert_eq!(out.positions(), again.positions());
    assert_eq!(out.indices(), again.indices());
}

#[test]
fn explicit_cad_boundaries_and_uv_charts_survive_across_coplanar_triangles() {
    let cube = cuboid(Vec3::splat(2.)).unwrap();
    let mut points = Vec::new();
    let mut uv = Vec::new();
    let mut normals = Vec::new();
    let mut faces = Vec::new();
    let mut labels = Vec::new();
    for (i, indices) in cube.indices().iter().enumerate() {
        let tri = indices.map(|v| cube.positions()[v as usize]);
        let [a, b, c] = tri;
        let n = (b - a).cross(c - a).normalize();
        // Only the labels separate triangles 0 and 1. Only the UVs
        // separate triangles 2 and 3.
        let label = if i == 0 { 100 } else { i as u32 / 2 };
        let shift = if i == 3 { 7. } else { 0. };
        let base = points.len() as u32;
        points.extend(tri);
        uv.extend(tri.map(|p| Vec2::new(p.y + shift, p.z)));
        normals.extend([n; 3]);
        faces.push([base, base + 1, base + 2]);
        labels.push(label);
    }
    let source = Mesh::new(points, faces)
        .unwrap()
        .with_uvs(uv)
        .unwrap()
        .with_normals(normals)
        .unwrap()
        .with_faces(labels)
        .unwrap();
    let out = remesh(&source, 0.36, settings()).unwrap().mesh;
    validate_solid(&out).unwrap();
    let mut areas = [0f32; 4];
    for (tri, &label) in out.indices().iter().zip(out.face_labels().unwrap()) {
        let [a, b, c] = tri.map(|i| out.positions()[i as usize]);
        let n = (b - a).cross(c - a);
        let shift = if out.uvs().unwrap()[tri[0] as usize].x > 4. {
            7.
        } else {
            0.
        };
        for &i in tri {
            let p = out.positions()[i as usize];
            let uv = out.uvs().unwrap()[i as usize];
            assert!(uv.abs_diff_eq(Vec2::new(p.y + shift, p.z), 2e-6));
            assert!(out.normals().unwrap()[i as usize].dot(n.normalize()) > 0.999);
        }
        match label {
            100 => areas[0] += n.length() * 0.5,
            0 => areas[1] += n.length() * 0.5,
            1 => areas[2 + usize::from(shift > 0.)] += n.length() * 0.5,
            _ => {}
        }
    }
    for area in areas {
        assert!((area - 2.).abs() < 1e-5);
    }
}

#[test]
fn invalid_models_fields_budgets_and_fidelity_fail_cleanly() {
    let open = Mesh::new(vec![Vec3::X, Vec3::Y, Vec3::Z], vec![[0, 1, 2]]).unwrap();
    assert!(remesh(&open, 0.3, settings()).is_err());
    let cube = cuboid(Vec3::ONE).unwrap();
    for length in [-1., 0., f32::INFINITY, f32::NAN] {
        assert!(remesh(&cube, length, settings()).is_err());
    }
    assert!(remesh_adaptive(&cube, settings(), |p| if p.x > 0. { 0.3 } else { f32::NAN }).is_err());
    let limited = RemeshOptions {
        max_triangles: 20,
        ..settings()
    };
    assert!(remesh(&cube, 0.01, limited).is_err());
    let strict = RemeshOptions {
        max_deviation: Some(0.0001),
        ..settings()
    };
    assert!(remesh(&sphere(1., 18, 9).unwrap(), 0.45, strict).is_err());
    assert!(remesh(&cube, 0.2, strict).is_ok());
}

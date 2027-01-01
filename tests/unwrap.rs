//! Independent atlas checks in non-square texture space.
use ironshot::{
    Mesh,
    geometry::{
        UnwrapOptions, UvAtlas, UvMethod, cuboid, cylinder, extrude_with_holes, rounded_rectangle,
        sphere, torus, unwrap_uv, validate_solid,
    },
    glam::{Vec2, Vec3, vec2, vec3},
};

fn options() -> UnwrapOptions {
    UnwrapOptions {
        width: 512,
        height: 320,
        padding: 3,
        ..Default::default()
    }
}

fn verify(source: &Mesh, atlas: &UvAtlas) {
    let settings = atlas.options();
    let size = vec2(settings.width as f32, settings.height as f32);
    let pad = settings.padding as f32;
    assert!((0.0..=1.0).contains(&atlas.stats.coverage));
    let output = &atlas.mesh;
    assert_eq!(output.face_labels(), source.face_labels());
    assert_eq!(output.indices().len(), source.indices().len());
    assert_eq!(atlas.source_vertices.len(), output.positions().len());
    for (i, chart) in atlas.islands.iter().enumerate() {
        assert!((chart.min * size).min_element() >= pad);
        assert!(((Vec2::ONE - chart.max) * size).min_element() >= pad);
        for other in &atlas.islands[..i] {
            let gap = (chart.min - other.max).max(other.min - chart.max);
            assert!((gap * size).max_element() >= 2. * pad);
        }
    }
    // Independent coverage oracle. Strictly interior pixel centers must
    // belong to at most one triangle, including within each chart.
    let mut hit = vec![false; (settings.width * settings.height) as usize];
    let mut area = 0.;
    for (i, tri) in output.indices().iter().enumerate() {
        let chart = atlas.islands[atlas.triangle_islands[i] as usize];
        assert_eq!(
            tri.map(|j| atlas.source_vertices[j as usize]),
            source.indices()[i]
        );
        let [a, b, c] = tri.map(|j| {
            let p = output.uvs().unwrap()[j as usize];
            assert!(p.cmpge(chart.min).all() && p.cmple(chart.max).all());
            (p * size).as_dvec2()
        });
        let twice = (b - a).perp_dot(c - a);
        assert!(twice > 0.);
        let [p, q, r] = source.indices()[i].map(|j| source.positions()[j as usize].as_dvec3());
        let factors = [
            a.distance(b) / p.distance(q),
            b.distance(c) / q.distance(r),
            c.distance(a) / r.distance(p),
        ];
        let max = factors.into_iter().fold(0., f64::max);
        let min = factors.into_iter().fold(f64::INFINITY, f64::min);
        assert!(max / min <= chart.max_stretch + 0.0003);
        area += 0.5 * twice;
        let lo = a.min(b).min(c).floor().as_uvec2();
        let hi = a.max(b).max(c).ceil().as_uvec2();
        for y in lo.y..hi.y {
            for x in lo.x..hi.x {
                let p = vec2(x as f32 + 0.5, y as f32 + 0.5).as_dvec2();
                if [(a, b), (b, c), (c, a)]
                    .iter()
                    .all(|&(u, v)| (v - u).perp_dot(p - u) > 1e-8)
                {
                    let k = (y * settings.width + x) as usize;
                    assert!(!hit[k], "UV overlap at {x},{y}");
                    hit[k] = true;
                }
            }
        }
    }
    let fraction = area / f64::from(settings.width * settings.height);
    assert!((fraction - atlas.stats.coverage).abs() < 1e-5);
}

#[test]
fn box_charts_keep_density_on_rectangular_textures_and_follow_animation() {
    let mesh = cuboid(vec3(6., 3., 1.)).unwrap();
    let atlas = unwrap_uv(&mesh, options()).unwrap();
    assert_eq!(atlas.islands.len(), 6);
    assert_eq!(atlas.mesh.positions().len(), 24);
    assert!(atlas.stats.max_stretch < 1.00001);
    assert!(atlas.stats.coverage > 0.5);
    let [low, high] = atlas.stats.density_range;
    assert!(high / low < 1.00001);
    validate_solid(&atlas.mesh).unwrap();
    verify(&mesh, &atlas);
    let next = cuboid(vec3(6., 3., 1.5)).unwrap();
    let animated = atlas.apply_to(&next).unwrap();
    assert_eq!(animated.uvs(), atlas.mesh.uvs());
    assert_eq!(animated.indices(), atlas.mesh.indices());
    for (i, p) in animated.positions().iter().enumerate() {
        assert_eq!(*p, next.positions()[atlas.source_vertices[i] as usize]);
    }
    let mut triangles = mesh.indices().to_vec();
    triangles.swap(0, 1);
    let reordered = Mesh::new(mesh.positions().to_vec(), triangles).unwrap();
    assert!(atlas.apply_to(&reordered).is_err());
}

#[test]
fn cylinder_side_unfolds_to_the_sum_of_chord_lengths() {
    let mesh = cylinder(1., 2., 48).unwrap();
    let atlas = unwrap_uv(&mesh, options()).unwrap();
    verify(&mesh, &atlas);
    assert_eq!(atlas.islands.len(), 3);
    let strip = atlas
        .islands
        .iter()
        .find(|i| i.method == UvMethod::Unfolded)
        .unwrap();
    assert_eq!(strip.triangles, 96);
    let dimensions =
        (strip.max - strip.min) * vec2(512., 320.) / (atlas.stats.texels_per_unit as f32);
    let perimeter = 96. * (std::f32::consts::PI / 48.).sin();
    assert!((dimensions.max_element() - perimeter).abs() < 1e-4);
    assert!((dimensions.min_element() - 2.).abs() < 1e-4);
    assert!(atlas.stats.max_stretch < 1.00005);
}

#[test]
fn curved_surfaces_limit_stretch_and_repeat_exactly() {
    for source in [sphere(1., 48, 24).unwrap(), torus(3., 1., 48, 20).unwrap()] {
        let atlas = unwrap_uv(&source, options()).unwrap();
        assert!(atlas.stats.max_stretch <= 1.3501);
        assert!(atlas.stats.coverage > 0.25);
        verify(&source, &atlas);
        let again = unwrap_uv(&source, options()).unwrap();
        assert_eq!(again.mesh.uvs(), atlas.mesh.uvs());
        assert_eq!(again.mesh.indices(), atlas.mesh.indices());
        assert_eq!(again.triangle_islands, atlas.triangle_islands);
    }
}

#[test]
fn duplicate_import_vertices_obey_labels_normals_and_texture_seams() {
    let p = [
        Vec3::ZERO,
        Vec3::X,
        Vec3::Y,
        Vec3::X,
        Vec3::X + Vec3::Y,
        Vec3::Y,
    ];
    let mesh = Mesh::new(p.to_vec(), vec![[0, 1, 2], [3, 4, 5]]).unwrap();
    let count = |m: &Mesh, opt| unwrap_uv(m, opt).unwrap().islands.len();
    assert_eq!(count(&mesh, options()), 1);
    let labeled = mesh.clone().with_faces(vec![91, 42]).unwrap();
    assert_eq!(count(&labeled, options()), 2);
    let ignore_labels = UnwrapOptions {
        respect_face_labels: false,
        ..options()
    };
    assert_eq!(count(&labeled, ignore_labels), 1);
    let uv = [Vec2::ZERO, Vec2::X, Vec2::Y].repeat(2);
    let imported = labeled
        .with_uvs(uv)
        .unwrap()
        .with_tangents(vec![Vec3::X.extend(1.); 6])
        .unwrap();
    assert_eq!(count(&imported, ignore_labels), 2);
    let opt = UnwrapOptions {
        respect_uv_seams: false,
        ..ignore_labels
    };
    let atlas = unwrap_uv(&imported, opt).unwrap();
    assert_eq!(atlas.islands.len(), 1);
    assert!(atlas.mesh.tangents().is_none());
    verify(&imported, &atlas);
    let normals = [Vec3::Z; 3].into_iter().chain([Vec3::X; 3]).collect();
    assert_eq!(count(&mesh.with_normals(normals).unwrap(), opt), 2);
}

#[test]
fn unpaired_and_non_manifold_edges_are_seams() {
    let mesh = Mesh::new(
        vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z, Vec3::NEG_Y],
        vec![[0, 1, 2], [1, 0, 3], [1, 0, 4]],
    )
    .unwrap();
    let atlas = unwrap_uv(
        &mesh,
        UnwrapOptions {
            crease_degrees: 180.,
            ..options()
        },
    )
    .unwrap();
    assert_eq!(atlas.islands.len(), 3);
    verify(&mesh, &atlas);
}

#[test]
fn perpendicular_panels_can_be_cut_or_unfolded() {
    let panel = Mesh::new(
        vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z],
        vec![[0, 1, 2], [1, 0, 3]],
    )
    .unwrap();
    assert_eq!(unwrap_uv(&panel, options()).unwrap().islands.len(), 2);
    let opt = UnwrapOptions {
        crease_degrees: 110.,
        ..options()
    };
    let atlas = unwrap_uv(&panel, opt).unwrap();
    assert_eq!(atlas.islands.len(), 1);
    assert_eq!(atlas.islands[0].method, UvMethod::Unfolded);
    assert!(atlas.stats.max_stretch < 1.00001);
    verify(&panel, &atlas);
}

#[test]
fn planar_cutouts_remain_empty_inside_their_uv_island() {
    let outer = rounded_rectangle(6., 6., 0., 0).unwrap();
    let hole = rounded_rectangle(2., 2., 0., 0).unwrap();
    let mesh = extrude_with_holes(&outer, &[&hole], 1.).unwrap();
    let atlas = unwrap_uv(&mesh, options()).unwrap();
    verify(&mesh, &atlas);
    let baked = atlas.bake_rgba8(|_, _| [255; 4]).unwrap();
    let caps = atlas
        .islands
        .iter()
        .filter(|c| c.triangles == 8)
        .collect::<Vec<_>>();
    assert_eq!(caps.len(), 2);
    for cap in caps {
        let p = (cap.min + cap.max) * vec2(256., 160.);
        let index = (p.y as usize * 512 + p.x as usize) * 4;
        assert_eq!(&baked.rgba()[index..index + 4], &[0; 4]);
    }
}

#[test]
fn baking_interpolates_in_source_order_and_extends_each_face_into_its_gutter() {
    let source = cuboid(Vec3::ONE).unwrap();
    let atlas = unwrap_uv(&source, options()).unwrap();
    let mut calls = 0;
    let baked = atlas
        .bake_rgba8(|t, w| {
            calls += 1;
            assert!(w.min_element() >= 0. && (w.element_sum() - 1.).abs() < 1e-6);
            let [a, b, c] = source.indices()[t].map(|i| source.positions()[i as usize]);
            let p = a * w.x + b * w.y + c * w.z;
            assert!((p.abs().max_element() - 0.5).abs() < 1e-6);
            [atlas.triangle_islands[t] as u8, 0, 0, 255]
        })
        .unwrap();
    assert_eq!(
        calls,
        baked
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] != 0)
            .count()
    );
    for (id, c) in atlas.islands.iter().enumerate() {
        let center = (c.min + c.max) * vec2(256., 160.);
        for x in [center.x, c.min.x * 512. - 1., c.max.x * 512. + 1.] {
            let offset = (center.y as usize * 512 + x as usize) * 4;
            assert_eq!(&baked.rgba()[offset..offset + 4], &[id as u8, 0, 0, 255]);
        }
    }
}

#[test]
fn rejects_invalid_dimensions_degenerate_faces_and_unfillable_padding() {
    let block = cuboid(Vec3::ONE).unwrap();
    for options in [
        UnwrapOptions {
            width: 0,
            ..options()
        },
        UnwrapOptions {
            max_stretch: 0.99,
            ..options()
        },
        UnwrapOptions {
            crease_degrees: f32::NAN,
            ..options()
        },
        UnwrapOptions {
            width: 12,
            height: 12,
            padding: 4,
            ..options()
        },
        UnwrapOptions {
            padding: u32::MAX,
            ..options()
        },
    ] {
        assert!(unwrap_uv(&block, options).is_err());
    }
    let line = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::X * 2.], vec![[0, 1, 2]]).unwrap();
    assert!(unwrap_uv(&line, options()).is_err());
}

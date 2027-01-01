//! Reference cases from Bloodshot b3410cf, verify/scene/clearance3d_tests.blood.
use ironshot::{
    Instance,
    clearance::{Surface, motion},
    geometry::cuboid,
    glam::{Mat4, Vec3, vec3},
};
fn slab(size: Vec3, transform: Mat4) -> Surface {
    let mesh = cuboid(size).unwrap();
    let s =
        Surface::new(&Instance::new(mesh, Default::default()).with_transform(transform)).unwrap();
    assert!(s.is_closed());
    s
}
fn close(x: f64, y: f64) {
    assert!((x - y).abs() < 1e-5, "got {x}, expected {y}");
}

#[test]
fn signed_points_and_world_space_gaps() {
    let s = slab(Vec3::splat(2.), Mat4::IDENTITY);
    for (p, d) in [
        (2.5 * Vec3::X, 1.5),
        (Vec3::splat(2.), 3f64.sqrt()),
        (Vec3::X * 0.25, -0.75),
        (vec3(1., 0.3, -0.4), 0.),
    ] {
        close(s.distance(p).unwrap(), d);
    }
    let unit = slab(Vec3::ONE, Mat4::IDENTITY);
    for (size, x, d) in [
        (1., 1.5, 0.5),
        (1., 1., 0.),
        (0.4, 0.55, -0.15),
        (1., 0.8, -0.2),
    ] {
        let b = slab(Vec3::splat(size), Mat4::from_translation(Vec3::X * x));
        close(unit.clearance(&b).minimum, d);
        close(b.clearance(&unit).minimum, d);
    }
    assert!(s.clearance(&unit).penetrating_vertices > 0);
}

#[test]
fn crossed_slabs_miss_every_vertex() {
    for z in [0., 0.02] {
        let a = slab(vec3(4., 0.2, 0.2), Mat4::IDENTITY);
        let b = slab(vec3(0.2, 4., 0.2), Mat4::from_translation(z * Vec3::Z));
        let report = a.clearance(&b);
        assert_eq!(report.penetrating_vertices, 0);
        assert!(report.minimum <= -0.089, "{report:?}");
    }
    let (a, b) = (37f32.to_radians(), 23f32.to_radians());
    let ra = Mat4::from_rotation_y(a) * Mat4::from_rotation_x(b);
    let rb = Mat4::from_rotation_y(-b) * Mat4::from_rotation_x(a);
    let x = slab(
        vec3(4., 0.16, 0.16),
        ra * Mat4::from_translation(Vec3::X * 0.7),
    );
    let y = slab(
        vec3(0.16, 4., 0.16),
        Mat4::from_translation(Vec3::Z * 0.01) * rb * Mat4::from_translation(-Vec3::Y * 0.5),
    );
    let report = x.clearance(&y);
    assert!(report.minimum < -0.01, "{report:?}");
}

#[test]
fn vertex_spike() {
    let report = motion(
        [
            &[Vec3::ZERO, Vec3::X],
            &[0.2 * Vec3::X, vec3(1., 0.5, 0.)],
            &[0.4 * Vec3::X, Vec3::X],
        ],
        std::time::Duration::from_millis(100),
    )
    .unwrap();
    close(report.speed, 5.);
    close(report.acceleration, 100.);
    assert_eq!((report.fastest, report.most_accelerated), (1, 1));
}

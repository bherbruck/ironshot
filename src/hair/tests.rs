use super::*;
use crate::geometry::StrandProfile;

fn straight() -> Groom {
    let guide = std::array::from_fn::<_, 10, _>(|i| StrandPoint {
        position: Vec3::X * i as f32 * 0.01,
        radius: 0.001 - i as f32 * 0.00005,
    });
    Groom::new(&[&guide]).unwrap()
}

fn tip(hair: &Groom) -> Vec3 {
    hair.guides().next().unwrap().last().unwrap().position
}

fn advance(hair: &mut Groom, frames: usize) {
    for _ in 0..frames {
        hair.step(1. / 60.).unwrap();
    }
}

#[test]
fn gravity_drag_and_root_preserve_length_and_taper() {
    let mut hair = straight();
    hair.settings.wind = Vec3::Z;
    advance(&mut hair, 120);
    assert!(tip(&hair).y < -0.002 && tip(&hair).z > 0.002);
    let path = hair.guides().next().unwrap();
    assert_eq!(path[0].position, Vec3::ZERO);
    for edge in path.windows(2) {
        assert!((edge[0].position.distance(edge[1].position) - 0.01).abs() < 1e-6);
        assert!(edge[0].radius > edge[1].radius);
    }
}

#[test]
fn styled_uneven_curl_retains_rest_shape() {
    let path = [
        Vec3::ZERO,
        Vec3::X,
        Vec3::new(1., 2., 0.),
        Vec3::new(0.5, 2., 1.),
    ]
    .map(|position| StrandPoint {
        position,
        radius: 0.01,
    });
    let mut hair = Groom::new(&[&path]).unwrap();
    hair.settings.gravity = Vec3::ZERO;
    advance(&mut hair, 20);
    for (actual, rest) in hair.guides().next().unwrap().iter().zip(path) {
        assert!(actual.position.distance(rest.position) < 1e-5);
    }
}

#[test]
fn moving_roots_are_pinned_and_the_run_is_replayable() {
    let mut hair = straight();
    hair.settings.gravity = Vec3::ZERO;
    hair.settings.root_compliance = 0.;
    let target = Root {
        position: Vec3::X * 0.01,
        rotation: Quat::from_rotation_z(0.5),
    };
    let run = |g: &mut Groom| {
        g.step_to(1. / 60., &[target]).unwrap();
        assert_eq!(g.roots().next(), Some(target));
        assert_eq!(g.guides().next().unwrap()[0].position, target.position);
        advance(g, 100);
        tip(g)
    };
    let first = run(&mut hair);
    assert!(first.y > 0.01);
    hair.reset();
    assert_eq!(first, run(&mut hair));
}

#[test]
fn contact_includes_local_radius_and_preserves_the_pin() {
    let mut hair = straight();
    let center = Vec3::new(0.045, -0.007, 0.);
    let radius = 0.011;
    let floor = -0.016;
    hair.colliders = vec![
        Collider::Sphere { center, radius },
        Collider::Plane {
            normal: Vec3::Y,
            offset: floor,
        },
    ];
    for _ in 0..60 {
        hair.step(1. / 60.).unwrap();
        for edge in hair.guides().next().unwrap().windows(2) {
            let point = edge[1];
            assert!((point.position.distance(edge[0].position) - 0.01).abs() < 1e-6);
            assert!(point.position.y >= floor + point.radius - 1e-6);
            assert!(point.position.distance(center) >= radius + point.radius - 1e-6);
        }
    }
    assert!(tip(&hair).y < -0.01);
}

#[test]
fn substeps_match_explicit_attachment_interpolation() {
    let mut single = straight();
    single.settings.substeps = 1;
    let mut batch = single.clone();
    batch.settings.substeps = 4;
    let start = single.roots().next().unwrap();
    let target = Root {
        position: Vec3::new(0.01, 0.01, 0.02),
        rotation: Quat::from_rotation_z(0.25),
    };
    batch.step_to(1. / 60., &[target]).unwrap();
    for i in 1..=4 {
        let t = i as f32 / 4.;
        single
            .step_to(
                1. / 240.,
                &[Root {
                    position: start.position.lerp(target.position, t),
                    rotation: start.rotation.slerp(target.rotation, t),
                }],
            )
            .unwrap();
    }
    assert!(tip(&batch).distance(tip(&single)) < 1e-6);
}

#[test]
fn two_guides_tessellate_as_tubes_or_ribbons() {
    let mut hair = straight();
    let path = hair.guides().next().unwrap().to_vec();
    hair = Groom::new(&[&path, &path[..2]]).unwrap();
    advance(&mut hair, 6);
    for profile in [
        StrandProfile::Tube { sides: 5 },
        StrandProfile::Ribbon {
            columns: 6,
            crown: 0.2,
        },
    ] {
        let mesh = hair
            .mesh(StrandOptions {
                profile,
                steps: 2,
                wide: Vec3::Z,
            })
            .unwrap();
        assert_eq!(mesh.positions().len(), (19 + 3) * 6);
        assert_eq!(mesh.indices().len(), 20 * 5 * 2);
    }
}

#[test]
fn invalid_data_fails_before_integration() {
    assert!(matches!(Groom::new(&[]), Err(HairError::Guide)));
    let point = StrandPoint {
        position: Vec3::ZERO,
        radius: 0.001,
    };
    assert!(matches!(Groom::new(&[&[point; 2]]), Err(HairError::Guide)));
    let mut hair = straight();
    let before = tip(&hair);
    assert_eq!(hair.step_to(1. / 60., &[]), Err(HairError::Roots));
    assert_eq!(hair.step(0.), Err(HairError::Settings));
    hair.colliders.push(Collider::Sphere {
        center: Vec3::ZERO,
        radius: -1.,
    });
    assert_eq!(hair.step(1. / 60.), Err(HairError::Collider));
    hair.settings.wind.x = f32::NAN;
    assert_eq!(hair.step(1. / 60.), Err(HairError::Settings));
    assert_eq!(tip(&hair), before);
}

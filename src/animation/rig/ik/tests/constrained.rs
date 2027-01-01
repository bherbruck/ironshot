use super::*;
use std::f32::consts::{FRAC_PI_2, PI};

fn same(a: Quat, b: Quat) -> bool {
    a.abs_diff_eq(b, 2e-6) || a.abs_diff_eq(-b, 2e-6)
}

#[test]
fn hinge_removes_swing_and_chooses_nearest_stop_across_seam() {
    let hinge = JointLimit::hinge(2. * Vec3::Z, -2.8, 0.4).unwrap();
    for (angle, expected) in [(0.1, 0.1), (0.8, 0.4), (3.1, -2.8), (-3.1, -2.8)] {
        let q = Quat::from_rotation_y(1.2) * Quat::from_rotation_z(angle);
        for input in [q, -q] {
            assert!(same(
                hinge.constrain(input).unwrap(),
                Quat::from_rotation_z(expected)
            ));
        }
    }
}

#[test]
fn clips_swing_and_twist_independently_even_at_the_pole() {
    let limit = JointLimit::swing_twist(Vec3::X, 0.7, -0.1, 0.2).unwrap();
    let input = Quat::from_rotation_z(1.2) * Quat::from_rotation_x(-1.);
    let expected = Quat::from_rotation_z(0.7) * Quat::from_rotation_x(-0.1);
    for q in [input, -input] {
        assert!(same(limit.constrain(q).unwrap(), expected));
    }
    let pole = Quat::from_rotation_y(PI);
    let full_swing = JointLimit::swing_twist(Vec3::X, PI, 0.5, 0.8).unwrap();
    for q in [pole, -pole] {
        let projected = limit.constrain(q).unwrap();
        assert!(same(projected, Quat::from_rotation_y(0.7)));
        assert!(same(limit.constrain(projected).unwrap(), projected));
        assert!(same(full_swing.constrain(q).unwrap(), q));
    }
}

#[test]
fn bind_relative_fk_and_ik_keep_side_branches_attached() {
    let root = Transform {
        translation: Vec3::new(-2., 1., 5.),
        scale: Vec3::splat(2.),
        rotation: Quat::from_rotation_y(0.3),
    };
    let shoulder = Transform {
        rotation: Quat::from_rotation_x(FRAC_PI_2),
        ..Default::default()
    };
    let joint = |parent, translation| Joint {
        parent: Some(parent),
        bind: Transform {
            translation,
            ..Default::default()
        },
    };
    let rig = Skeleton::new([
        Joint {
            parent: None,
            bind: root,
        },
        Joint {
            parent: Some(0),
            bind: shoulder,
        },
        joint(1, Vec3::Y),
        joint(1, Vec3::X),
        joint(3, Vec3::X),
    ])
    .unwrap();
    let hinge = JointLimit::hinge(Vec3::Z, 0., 1.2).unwrap();
    let chain = IkChain::new(
        &rig,
        1,
        4,
        [(1, hinge), (3, JointLimit::LOCKED), (4, JointLimit::LOCKED)],
    )
    .unwrap();
    let pose = rig.bind_pose().unwrap();
    let mut locals = pose.local_transforms().to_vec();
    locals[1].rotation *= Quat::from_rotation_z(2.);
    let clamped = chain.constrain(&rig.pose(&locals).unwrap()).unwrap();
    assert!(same(
        clamped.locals[1].rotation,
        shoulder.rotation * Quat::from_rotation_z(1.2)
    ));
    let local = shoulder.rotation * Quat::from_rotation_z(0.6);
    let result = chain
        .solve(
            &pose,
            IkTarget {
                position: root.matrix().transform_point3(local * Vec3::X * 2.),
                rotation: Some(root.rotation * local * Quat::from_rotation_z(0.45)),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(result.position_error < 2e-6);
    assert!((result.rotation_error.unwrap() - 0.45).abs() < 2e-6);
    assert!(same(result.pose.locals[1].rotation, local));
    assert_eq!(result.pose.global[0], pose.global[0]);
    assert_eq!(result.pose.locals[2], pose.locals[2]);
    assert!(
        pos(&result.pose, 2).abs_diff_eq(root.matrix().transform_point3(local * Vec3::Y), 2e-6)
    );
    assert_eq!(pose.locals[1], shoulder);
}

#[test]
fn three_planar_hinges_escape_straight_line_and_solve_both_sides() {
    let input = arm(&[1., 1., 0.7]);
    let hinge = JointLimit::hinge(Vec3::Z, -PI, PI).unwrap();
    let elbow = JointLimit::hinge(Vec3::Z, -2.55, 0.).unwrap();
    let chain = IkChain::new(input.skeleton(), 0, 3, [(0, hinge), (1, elbow), (2, hinge)]).unwrap();
    for position in [
        Vec3::X * 2.699,
        Vec3::X * 1.6,
        Vec3::new(-1.5, 1., 0.),
        Vec3::new(0.7, -1., 0.),
        Vec3::ZERO,
    ] {
        let solved = chain
            .solve(
                &input,
                IkTarget {
                    position,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(solved.position_error < 2e-5, "{position:?} => {solved:?}");
        let locals = solved.pose.local_transforms();
        for (&i, limit) in [0, 1, 2].iter().zip([hinge, elbow, hinge]) {
            assert!(same(
                locals[i].rotation,
                limit.constrain(locals[i].rotation).unwrap()
            ));
            assert_eq!(locals[i + 1].translation, input.locals[i + 1].translation);
        }
    }
}

#[test]
fn constrained_ball_and_hinge_follow_a_three_dimensional_arc() {
    let mut pose = arm(&[1.2, 0.8, 0.6]);
    let limits = [
        (0, JointLimit::swing_twist(Vec3::X, 1.4, -0.7, 0.7).unwrap()),
        (1, JointLimit::hinge(Vec3::Z, -2.4, -0.15).unwrap()),
        (
            2,
            JointLimit::swing_twist(Vec3::X, 0.55, -0.4, 0.4).unwrap(),
        ),
    ];
    let chain = IkChain::new(pose.skeleton(), 0, 3, limits).unwrap();
    for frame in 0..36 {
        let t = frame as f32 * PI / 18.;
        let result = chain
            .solve(
                &pose,
                IkTarget {
                    position: Vec3::new(1.8 + 0.2 * t.cos(), 0.3 * t.sin(), 0.4 * t.cos()),
                    rotation: Some(Quat::IDENTITY),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(result.position_error < 2e-5, "frame {frame} => {result:?}");
        assert!(result.rotation_error.unwrap() < 2e-6);
        pose = result.pose;
        for (i, limit) in limits {
            let q = pose.locals[i].rotation;
            assert!(same(limit.constrain(q).unwrap(), q));
        }
    }
}

#[test]
fn poles_softness_stretch_and_unreachable_stops() {
    let input = arm(&[1., 1.]);
    let hinge = JointLimit::hinge(Vec3::Z, -PI, PI).unwrap();
    let chain = IkChain::new(input.skeleton(), 0, 2, [(0, hinge), (1, hinge)]).unwrap();
    for sign in [-1., 1.] {
        let target = IkTarget {
            position: Vec3::X * 1.2,
            pole: Some(Vec3::Y * sign),
            ..Default::default()
        };
        let solved = chain.solve(&input, target).unwrap();
        assert!(solved.position_error < 2e-6);
        assert!((pos(&solved.pose, 1).y - sign * 0.8).abs() < 2e-6);
    }
    let far = IkTarget {
        position: Vec3::X * 3.,
        softness: 0.25,
        ..Default::default()
    };
    let soft = chain.solve(&input, far).unwrap();
    assert!(soft.position_error > 1.);
    let stretched = chain
        .solve(
            &input,
            IkTarget {
                stretch: true,
                ..far
            },
        )
        .unwrap();
    assert!(stretched.position_error < 2e-6);
    let stop = JointLimit::hinge(Vec3::Z, -0.2, 0.4).unwrap();
    let limited =
        IkChain::new(input.skeleton(), 0, 2, [(0, stop), (1, JointLimit::LOCKED)]).unwrap();
    let blocked = limited
        .solve(
            &input,
            IkTarget {
                position: Vec3::Y * 2.,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(same(
        blocked.pose.locals[0].rotation,
        Quat::from_rotation_z(0.4)
    ));
    assert!(blocked.position_error > 1.);
}

#[test]
fn invalid_limits_and_foreign_skeletons_are_rejected() {
    for axis in [Vec3::ZERO, Vec3::NAN, Vec3::INFINITY] {
        assert!(JointLimit::hinge(axis, -1., 1.).is_err());
    }
    for angle in [f32::NAN, f32::INFINITY, -0.1, 3.2] {
        assert!(JointLimit::swing_twist(Vec3::X, angle, -1., 1.).is_err());
    }
    for (min, max) in [(0., -1.), (f32::NAN, 1.), (-4., 0.), (0., 4.)] {
        assert!(JointLimit::hinge(Vec3::Y, min, max).is_err());
    }
    assert!(JointLimit::FREE.constrain(Quat::NAN).is_err());
    let pose = arm(&[1., 1.]);
    let skeleton = pose.skeleton();
    let lock = (1, JointLimit::LOCKED);
    assert!(matches!(
        IkChain::new(skeleton, 0, 2, [lock, lock]),
        Err(IkError::LimitJoint(1))
    ));
    assert!(matches!(
        IkChain::new(skeleton, 1, 2, [(0, JointLimit::FREE)]),
        Err(IkError::LimitJoint(0))
    ));
    let chain = IkChain::new(skeleton, 0, 2, []).unwrap();
    let other = arm(&[1., 1.]);
    assert!(matches!(
        chain.solve(&other, IkTarget::default()),
        Err(IkError::Rig(RigError::SkeletonMismatch))
    ));
}

use super::*;
use crate::{
    Transform,
    animation::rig::{Joint, Skeleton},
};

mod constrained;

fn arm(lengths: &[f32]) -> Pose {
    let mut joints = vec![Joint::default()];
    for (i, &length) in lengths.iter().enumerate() {
        joints.push(Joint {
            parent: Some(i),
            bind: Transform {
                translation: Vec3::X * length,
                ..Default::default()
            },
        });
    }
    Skeleton::new(joints).unwrap().bind_pose().unwrap()
}

fn pos(pose: &Pose, id: usize) -> Vec3 {
    pose.joint_matrices()[id].w_axis.truncate()
}

#[test]
fn analytic_pole_mirrors_elbow_and_preserves_lengths() {
    let input = arm(&[3., 4.]);
    for sign in [-1., 1.] {
        let target = IkTarget {
            position: Vec3::X * 5.,
            pole: Some(Vec3::Z * sign),
            ..Default::default()
        };
        let pose = input.solve_ik(0, 2, target).unwrap();
        assert!(pos(&pose, 2).abs_diff_eq(target.position, 2e-6));
        assert!(pos(&pose, 1).abs_diff_eq(Vec3::new(1.8, 0., 2.4 * sign), 2e-6));
    }
    assert_eq!(pos(&input, 2), Vec3::X * 7.);
}

#[test]
fn clamps_both_limits_and_can_fold_to_the_root() {
    for (a, b) in [(2., 5.), (5., 2.), (3., 3.)] {
        let input = arm(&[a, b]);
        let folded = input.solve_ik(0, 2, IkTarget::default()).unwrap();
        assert!(pos(&folded, 2).abs_diff_eq(Vec3::X * (a - b).abs(), 2e-6));
        let far = IkTarget {
            position: Vec3::Y * 100.,
            ..Default::default()
        };
        let extended = input.solve_ik(0, 2, far).unwrap();
        assert!(pos(&extended, 2).abs_diff_eq(Vec3::Y * (a + b), 2e-6));
    }
}

#[test]
fn soft_reach_with_optional_stretch() {
    let input = arm(&[1., 1.]);
    let target = IkTarget {
        position: Vec3::X * 2.,
        softness: 0.5,
        ..Default::default()
    };
    let soft = input.solve_ik(0, 2, target).unwrap();
    assert!((pos(&soft, 2).x - (2. - 0.5 / std::f32::consts::E)).abs() < 1e-6);
    let stretched = input
        .solve_ik(
            0,
            2,
            IkTarget {
                stretch: true,
                ..target
            },
        )
        .unwrap();
    assert!(pos(&stretched, 2).abs_diff_eq(target.position, 2e-6));
    assert!(pos(&stretched, 1).length() > 1.);
}

#[test]
fn solves_in_rotated_scaled_parent_coordinates_with_tip_orientation() {
    let input = arm(&[1., 2., 3.]);
    let mut locals = input.local_transforms().to_owned();
    locals[0].scale = Vec3::splat(0.5);
    locals[0].rotation = Quat::from_rotation_y(0.8);
    locals[1].rotation = Quat::from_rotation_x(0.5);
    let input = input.skeleton().pose(&locals).unwrap();
    let rotation = Quat::from_rotation_z(0.23);
    let target = IkTarget {
        position: Vec3::new(0.2, 1., -0.7),
        rotation: Some(rotation),
        ..Default::default()
    };
    let solved = input.solve_ik(1, 3, target).unwrap();
    assert!(pos(&solved, 3).abs_diff_eq(target.position, 2e-6));
    assert!(
        solved.joint_matrices()[3]
            .transform_vector3(Vec3::X)
            .abs_diff_eq(rotation * Vec3::X * 0.5, 1e-5)
    );
    assert_eq!(input.joint_matrices()[0], solved.joint_matrices()[0]);
}

#[test]
fn long_chains_keep_lengths_even_on_axis() {
    let input = arm(&[1., 1.5, 1., 1.5]);
    for target in [
        Vec3::ZERO,
        Vec3::X * 2.,
        Vec3::new(1., 2., 1.),
        Vec3::NEG_X * 4.8,
        Vec3::Y * 4.9999,
    ] {
        let pose = input
            .solve_ik(
                0,
                4,
                IkTarget {
                    position: target,
                    pole: Some(Vec3::Y),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            pos(&pose, 4).abs_diff_eq(target, 1e-4),
            "{target:?} => {:?}",
            pos(&pose, 4)
        );
        for (i, len) in [1., 1.5, 1., 1.5].into_iter().enumerate() {
            assert!((pos(&pose, i + 1).distance(pos(&pose, i)) - len).abs() < 1e-5);
        }
    }
}

#[test]
fn rejects_bad_inputs() {
    let pose = arm(&[1., 0.]);
    assert!(matches!(
        pose.solve_ik(0, 2, IkTarget::default()),
        Err(IkError::Segment(2))
    ));
    assert!(matches!(
        pose.solve_ik(2, 0, IkTarget::default()),
        Err(IkError::Chain)
    ));
    assert!(matches!(
        pose.solve_ik(0, 9, IkTarget::default()),
        Err(IkError::Chain)
    ));
    assert!(matches!(
        pose.solve_ik(
            0,
            1,
            IkTarget {
                position: Vec3::NAN,
                ..Default::default()
            }
        ),
        Err(IkError::Target)
    ));
    let mut locals = pose.local_transforms().to_owned();
    locals[0].scale.x = 2.;
    let pose = pose.skeleton().pose(&locals).unwrap();
    assert!(matches!(
        pose.solve_ik(0, 1, IkTarget::default()),
        Err(IkError::Scale(0))
    ));
}

# Joint limits and inverse kinematics

Run the inspection arm on the CPU with the default features enabled.

```sh
cargo run --release --example constrained_rig -- survey.gif
cargo run --release --example constrained_rig -- survey.png 12
```

The probe scans a circular path over a machined ring in 80 frames at 25 fps. A ball joint steers the arm, two hinges bend in one plane and the probe keeps a vertical axis. Each frame solves from a bent reference pose facing the target so it can be rendered independently. The example checks the largest tip error across the loop, including when it exports a single PNG.

## Choose a solver

Use `Pose::solve_ik` for unconstrained reaches. Two links use an analytic triangle and longer chains use FABRIK. For hard stops, build an `IkChain` once and reuse it across samples of the same skeleton. Use `IkChain::constrain` alone to limit a clip or a manually posed rig.

```rust
use ironshot::{
    Transform,
    animation::rig::{IkChain, IkTarget, Joint, JointLimit, Skeleton},
    glam::{Quat, Vec3},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let link = |parent, length| Joint {
        parent: Some(parent),
        bind: Transform {
            translation: Vec3::X * length,
            ..Default::default()
        },
    };
    let rig = Skeleton::new([
        Joint::default(),
        link(0, 1.2),
        link(1, 0.8),
        link(2, 0.6),
    ])?;
    let arm = IkChain::new(&rig, 0, 3, [
        (0, JointLimit::swing_twist(Vec3::X, 1.4, -0.7, 0.7)?),
        (1, JointLimit::hinge(Vec3::Z, -2.4, -0.15)?),
        (2, JointLimit::swing_twist(Vec3::X, 0.55, -0.4, 0.4)?),
    ])?;
    let pose = rig.bind_pose()?;
    let result = arm.solve(&pose, IkTarget {
        position: Vec3::new(2., 0., 0.4),
        rotation: Some(Quat::IDENTITY),
        ..Default::default()
    })?;
    assert!(result.position_error < 2e-5);
    let probe = result.pose.joint_matrices()[3];
    println!("Probe position {:?}", probe.w_axis.truncate());
    Ok(())
}
```

## Coordinate conventions

- Joint IDs index `Skeleton::joints()`. The root must be a strict ancestor of the tip. Side branches keep their local transforms and follow their solved parent.
- A limit applies to `bind.rotation.inverse() * local.rotation`. Specify the axis in the joint's rest coordinates. The sign follows the right-hand rule and all angles are in radians. Each axis must be finite and nonzero.
- A hinge keeps only rotation around its axis. A swing/twist limit splits the relative quaternion into a twist about the axis followed by a swing that tilts the axis inside a circular cone. The swing half-angle ranges from 0 to π. Twist bounds form an ordered interval inside [−π, π]. At an exactly opposite swing the twist is ambiguous. A full cone preserves the orientation at this singularity. A narrower cone uses zero twist before clamping.
- `JointLimit::LOCKED` restores the bind rotation. Omitted joints are free. To hold a nonzero hinge angle, pass the same value for both bounds.
- Supply the target and pole in model space, before the scene instance transform. Convert a world point with `instance.transform.inverse().transform_point3(world_point)`. All ancestors of the tip must have positive uniform scale and each link must have nonzero length.

## Playback and contact

For interactive dragging, pass the last solved pose into the next call and omit the pole to favor continuity. For repeatable random access, start from a clip sample or the bind pose and supply a pole near the desired elbow or knee. The pole guides the bend and can yield to the limits. Stretch changes local translations, so start each stretch solve from the original sample to avoid carrying extra length between frames.

The solver applies limits during damped least squares and cyclic coordinate descent. It tries up to three starting configurations with up to 64 refinement sweeps each. A constrained chain may have several solutions or get stuck at a local minimum. Inspect `position_error` in model units before assuming contact. Soft reach can leave a deliberate gap. Tip orientation is applied after solving position and can be restricted separately by a tip limit. `rotation_error` reports the remaining angular error in radians when a rotation was requested.

Attach rigid parts using `pose.joint_matrices()[id] * local_offset`. For weighted meshes pass the solved pose to `Skin::deform`. Neither operation requires changing the original mesh or bind pose.

//! Inverse kinematics in model space. Positions are solved in double precision
//! before converting the resulting swings to local joint rotations.

use super::{Pose, RigError, Skeleton};
use glam::{DQuat, DVec3, Quat, Vec3};

mod constrained;
mod limit;
pub use constrained::{IkChain, IkSolution};
pub use limit::JointLimit;

#[derive(Debug, thiserror::Error)]
pub enum IkError {
    #[error("the IK root must be a strict ancestor of the tip")]
    Chain,
    #[error("IK requires finite targets, unit rotations and nonnegative softness")]
    Target,
    #[error("joint {0} needs positive uniform scale for inverse kinematics")]
    Scale(usize),
    #[error("the segment ending at joint {0} has zero length")]
    Segment(usize),
    #[error(
        "joint limit requires a finite nonzero axis, swing in [0, pi] and ordered twist bounds in [-pi, pi]"
    )]
    Limit,
    #[error("joint {0} is outside the IK chain or already has a limit")]
    LimitJoint(usize),
    #[error(transparent)]
    Rig(#[from] RigError),
}

/// All targets are in model coordinates, before the instance transform.
#[derive(Debug, Clone, Copy, Default)]
pub struct IkTarget {
    pub position: Vec3,
    /// Attract the elbow or knee toward this point around the reach axis.
    /// Omit to favor the input pose's bend direction.
    pub pole: Option<Vec3>,
    /// Desired tip orientation. Omit to retain its local rotation.
    pub rotation: Option<Quat>,
    /// Distance before full extension at which exponential easing begins.
    pub softness: f32,
    /// Increase segment lengths proportionally to reach beyond extension
    /// or retain exact contact during softening.
    pub stretch: bool,
}

impl Pose {
    /// Solve an articulated chain without changing the input pose. Works
    /// on a clip sample or the result of an earlier constraint. Siblings
    /// inherit the solved parent rotation through normal forward kinematics.
    ///
    /// Two links use an analytic solution. Longer chains use up to 64
    /// forward/backward reaching iterations (FABRIK). Unreachable targets
    /// clamp to the inner or outer reach. All ancestors of the tip must
    /// have positive, uniform scale. Joint limits are not applied.
    pub fn solve_ik(&self, root: usize, tip: usize, target: IkTarget) -> Result<Self, IkError> {
        let chain = joint_path(&self.skeleton, root, tip)?;
        let Reach {
            mut parent,
            points,
            stretch,
            ..
        } = self.reach(&chain, target)?;
        let mut locals = self.locals.clone();
        for (span, indices) in points.windows(2).zip(chain.windows(2)) {
            let (a, b) = (indices[0], indices[1]);
            let current = (parent * locals[a].rotation).normalize();
            let axis = current.as_dquat() * locals[b].translation.as_dvec3().normalize();
            let desired = (span[1] - span[0]).normalize();
            let swing = DQuat::from_rotation_arc(axis.normalize(), desired);
            let world = (swing.as_quat() * current).normalize();
            locals[a].rotation = (parent.conjugate() * world).normalize();
            locals[b].translation = (locals[b].translation.as_dvec3() * stretch).as_vec3();
            parent = world;
        }
        if let Some(rotation) = target.rotation {
            locals[tip].rotation = (parent.conjugate() * rotation).normalize();
        }
        Ok(self.skeleton.pose(&locals)?)
    }

    fn reach(&self, chain: &[usize], target: IkTarget) -> Result<Reach, IkError> {
        if !target.position.is_finite()
            || target.pole.is_some_and(|p| !p.is_finite())
            || target.rotation.is_some_and(|q| !q.is_normalized())
            || !target.softness.is_finite()
            || target.softness < 0.
        {
            return Err(IkError::Target);
        }
        let joints = self.skeleton.joints();
        let root = chain[0];
        let tip = chain[chain.len() - 1];

        // Compose just the required parent orientation. A sheared or
        // reflected ancestor would invalidate the spherical reach model.
        let mut parent = Quat::IDENTITY;
        let mut ancestor = joints[tip].parent;
        while let Some(i) = ancestor {
            let local = self.locals[i];
            if local.scale.x <= 0. || local.scale != Vec3::splat(local.scale.x) {
                return Err(IkError::Scale(i));
            }
            if i < root {
                parent = local.rotation * parent;
            }
            ancestor = joints[i].parent;
        }
        parent = parent.normalize();
        let mut points: Vec<_> = chain
            .iter()
            .map(|&i| self.global[i].w_axis.truncate().as_dvec3())
            .collect();
        let mut lengths = Vec::with_capacity(chain.len() - 1);
        for (i, pair) in points.windows(2).enumerate() {
            let length = pair[0].distance(pair[1]);
            if length == 0. {
                return Err(IkError::Segment(chain[i + 1]));
            }
            lengths.push(length);
        }
        let stretch = solve(&mut points, &lengths, target);
        Ok(Reach {
            parent,
            points,
            lengths,
            stretch,
        })
    }
}

struct Reach {
    parent: Quat,
    points: Vec<DVec3>,
    lengths: Vec<f64>,
    stretch: f64,
}

fn joint_path(skeleton: &Skeleton, root: usize, tip: usize) -> Result<Vec<usize>, IkError> {
    let joints = skeleton.joints();
    if tip >= joints.len() || root >= tip {
        return Err(IkError::Chain);
    }
    let mut chain = vec![tip];
    let mut index = tip;
    while index != root {
        index = joints[index].parent.ok_or(IkError::Chain)?;
        chain.push(index);
    }
    chain.reverse();
    Ok(chain)
}

fn solve(points: &mut [DVec3], lengths: &[f64], target: IkTarget) -> f64 {
    let n = lengths.len();
    let root = points[0];
    let reach: f64 = lengths.iter().sum();
    let longest = lengths.iter().copied().fold(0., f64::max);
    let inner = (2. * longest - reach).max(0.);
    let delta = target.position.as_dvec3() - root;
    let distance = delta.length();
    let axis = delta
        .try_normalize()
        .or_else(|| (points[n] - root).try_normalize())
        .unwrap_or_else(|| (points[1] - root).normalize());
    let soft = f64::from(target.softness).min(reach - inner);
    let start = reach - soft;
    let radius = if soft > 0. && distance > start {
        start - soft * ((start - distance) / soft).exp_m1()
    } else {
        distance.clamp(inner, reach)
    };
    let stretch = if target.stretch && distance > radius && radius > 0. {
        distance / radius
    } else {
        1.
    };
    let perpendicular = |p: DVec3| (p - root).reject_from_normalized(axis).try_normalize();
    let pole = target
        .pole
        .and_then(|p| perpendicular(p.as_dvec3()))
        .or_else(|| points[1..n].iter().copied().find_map(perpendicular))
        .unwrap_or_else(|| axis.any_orthonormal_vector());
    let goal = root + axis * radius;
    if radius == reach || (radius == inner && inner > 0.) {
        for (i, &length) in lengths.iter().enumerate() {
            let sign = if radius < reach && length != longest {
                -1.
            } else {
                1.
            };
            points[i + 1] = points[i] + axis * (length * sign);
        }
    } else if n == 2 {
        let [a, b] = [lengths[0], lengths[1]];
        let along = if radius == 0. {
            0.
        } else {
            0.5 * (radius + (a - b) * reach / radius)
        };
        let height = ((a - along) * (a + along)).max(0.).sqrt();
        points[1] = root + axis * along + pole * height;
        points[2] = goal;
    } else {
        fabrik(points, lengths, goal, pole, axis, reach);
    }
    stretch
}

fn fabrik(
    points: &mut [DVec3],
    lengths: &[f64],
    goal: DVec3,
    pole: DVec3,
    axis: DVec3,
    reach: f64,
) {
    let n = lengths.len();
    let root = points[0];
    let lateral = |p: DVec3| (p - root).reject_from_normalized(axis);
    // A perfectly straight chain can stick on the reach axis. Start with
    // a shallow arc in the preferred plane to break that symmetry.
    if points[1..n]
        .iter()
        .all(|&p| lateral(p).length() < 1e-7 * reach)
    {
        for (i, p) in points[1..n].iter_mut().enumerate() {
            let t = (i + 1) as f64 / n as f64;
            *p += pole * (0.6 * t * (1. - t) * reach);
        }
    }
    for _ in 0..64 {
        points[n] = goal;
        for i in (0..n).rev() {
            let direction = (points[i] - points[i + 1]).try_normalize().unwrap_or(-axis);
            points[i] = points[i + 1] + direction * lengths[i];
        }
        points[0] = root;
        for i in 0..n {
            let direction = (points[i + 1] - points[i]).try_normalize().unwrap_or(axis);
            points[i + 1] = points[i] + direction * lengths[i];
        }
        if points[n].distance(goal) <= 1e-7 * reach {
            break;
        }
    }
    if points[n].distance(goal) > 1e-7 * reach {
        close_chain(points, lengths, goal, pole);
    }
    // Rotate the entire solution to the pole around the root-tip line.
    // All link lengths and the endpoint are preserved.
    let axis = (points[n] - root).try_normalize().unwrap_or(axis);
    if let Some(side) = points[1..n]
        .iter()
        .find_map(|&p| (p - root).reject_from_normalized(axis).try_normalize())
    {
        let angle = axis.dot(side.cross(pole)).atan2(side.dot(pole));
        let rotation = DQuat::from_axis_angle(axis, angle);
        for p in &mut points[1..n] {
            *p = root + rotation * (*p - root);
        }
    }
}

// Near full extension FABRIK can converge slowly. Walk back from the
// exact goal, keeping each joint on the sphere around its child and
// inside the annulus reachable by all its ancestors.
fn close_chain(points: &mut [DVec3], lengths: &[f64], goal: DVec3, pole: DVec3) {
    let root = points[0];
    let n = lengths.len();
    let mut outer = 0.;
    let mut longest: f64 = 0.;
    let mut bounds = Vec::with_capacity(n);
    for &length in lengths {
        outer += length;
        longest = longest.max(length);
        bounds.push(((2. * longest - outer).max(0.), outer));
    }
    points[n] = goal;
    for i in (1..n).rev() {
        let child = points[i + 1] - root;
        let old = points[i] - root;
        let b = lengths[i];
        let Some(axis) = child.try_normalize() else {
            points[i] = root + b * old.try_normalize().unwrap_or(pole);
            continue;
        };
        let d = child.length();
        let (inner, outer) = bounds[i - 1];
        let a = old
            .length()
            .max(inner)
            .max((d - b).abs())
            .min(outer)
            .min(d + b);
        let x = 0.5 * (d + (a - b) * (a + b) / d);
        let y = ((a - x) * (a + x)).max(0.).sqrt();
        let side = old
            .reject_from_normalized(axis)
            .try_normalize()
            .or_else(|| pole.reject_from_normalized(axis).try_normalize())
            .unwrap_or_else(|| axis.any_orthonormal_vector());
        points[i] = root + axis * x + side * y;
    }
}

#[cfg(test)]
mod tests;

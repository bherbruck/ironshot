use super::{IkError, IkTarget, JointLimit, Pose, RigError, Skeleton, joint_path};
use glam::{DMat3, DQuat, DVec3};
use std::sync::Arc;

/// A reusable path through a skeleton, including a limit for the tip.
/// Cloning the source skeleton preserves its identity.
#[derive(Debug, Clone)]
pub struct IkChain {
    skeleton: Skeleton,
    path: Vec<usize>,
    limits: Vec<JointLimit>,
}

/// Best feasible pose found. Residuals compare the final pose to the
/// originally requested target, including the effects of soft reach.
#[derive(Debug)]
pub struct IkSolution {
    pub pose: Pose,
    /// Euclidean distance in model units.
    pub position_error: f64,
    /// Shortest angular distance in radians when a tip rotation was requested.
    pub rotation_error: Option<f64>,
    /// Total constraint refinement sweeps across all starting poses.
    pub iterations: usize,
}

impl IkChain {
    /// Indices are skeleton joint IDs. Unspecified joints are free.
    /// A limit can be specified once per joint on the root-to-tip path.
    pub fn new(
        skeleton: &Skeleton,
        root: usize,
        tip: usize,
        limits: impl IntoIterator<Item = (usize, JointLimit)>,
    ) -> Result<Self, IkError> {
        let path = joint_path(skeleton, root, tip)?;
        let mut slots = vec![None; path.len()];
        for (joint, limit) in limits {
            let index = path
                .binary_search(&joint)
                .map_err(|_| IkError::LimitJoint(joint))?;
            if slots[index].replace(limit).is_some() {
                return Err(IkError::LimitJoint(joint));
            }
        }
        let limits = slots
            .into_iter()
            .map(|l| l.unwrap_or(JointLimit::FREE))
            .collect();
        Ok(Self {
            skeleton: skeleton.clone(),
            path,
            limits,
        })
    }

    fn check(&self, input: &Pose) -> Result<(), IkError> {
        if !Arc::ptr_eq(&self.skeleton.0, &input.skeleton.0) {
            return Err(RigError::SkeletonMismatch.into());
        }
        Ok(())
    }

    /// Clamp a sampled animation or an FK pose without doing any IK.
    pub fn constrain(&self, input: &Pose) -> Result<Pose, IkError> {
        self.check(input)?;
        let mut locals = input.locals.clone();
        for (&i, limit) in self.path.iter().zip(&self.limits) {
            let bind = self.skeleton.joints()[i].bind.rotation;
            let delta = (bind.conjugate() * locals[i].rotation).normalize();
            locals[i].rotation = (bind * limit.constrain(delta)?).normalize();
        }
        Ok(self.skeleton.pose(&locals)?)
    }

    /// Solve for position first, then apply the requested orientation to
    /// the tip within its own limits. A pole guides the initial bend.
    /// Without a pole, the input pose is refined first for continuity.
    ///
    /// Limits apply during every step. Infeasible targets return a pose
    /// with residual error. As with [`Pose::solve_ik`], every ancestor of
    /// the tip must have positive uniform scale.
    pub fn solve(&self, input: &Pose, target: IkTarget) -> Result<IkSolution, IkError> {
        self.check(input)?;
        let reach = input.reach(&self.path, target)?;
        let n = self.path.len() - 1;
        let tip = self.path[n];
        let origin = reach.points[0];
        let length = reach.lengths.iter().sum::<f64>();
        let parent = reach.parent.as_dquat().normalize();
        // Normalize lengths for scale-independent damping and tolerances.
        let goal = if target.softness > 0. && !target.stretch {
            (reach.points[n] - origin) / length
        } else {
            (target.position.as_dvec3() - origin) / (length * reach.stretch)
        };
        let mut links = Vec::with_capacity(n);
        let mut seed = Vec::with_capacity(n);
        for (k, indices) in self.path.windows(2).enumerate() {
            let [i, child] = [indices[0], indices[1]];
            let bind = self.skeleton.joints()[i]
                .bind
                .rotation
                .as_dquat()
                .normalize();
            let delta = (bind.conjugate() * input.locals[i].rotation.as_dquat()).normalize();
            let limit = self.limits[k];
            seed.push(limit.project(delta));
            links.push(Link {
                bind,
                offset: input.locals[child].translation.as_dvec3().normalize()
                    * (reach.lengths[k] / length),
                limit,
                pivot: DVec3::ZERO,
                frame: DQuat::IDENTITY,
            });
        }

        let mut best = seed.clone();
        let mut error = f64::INFINITY;
        let mut iterations = 0;
        let mut trial = seed.clone();
        let mut rotations = seed.clone();
        for attempt in 0..3 {
            rotations.copy_from_slice(&seed);
            if attempt == 2 {
                // Straight or folded hinges can be stationary even when
                // the goal is reachable. Start inside the allowed bends.
                for (q, link) in rotations.iter_mut().zip(&links).skip(1) {
                    if link.limit.swing == 0. {
                        *q = link.limit.bend();
                    }
                }
            } else if (attempt == 0) == target.pole.is_some() {
                // Aim each link at the unconstrained solution, accounting
                // for the already constrained rotation of its parent.
                let mut world = parent;
                for ((q, link), span) in rotations
                    .iter_mut()
                    .zip(&links)
                    .zip(reach.points.windows(2))
                {
                    let frame = world * link.bind;
                    *q = link.aim(
                        *q,
                        *q * link.offset,
                        frame.conjugate() * (span[1] - span[0]),
                    );
                    world = frame * *q;
                }
            }
            let (sweeps, distance) = refine(&mut links, &mut rotations, &mut trial, parent, goal);
            iterations += sweeps;
            if distance < error {
                error = distance;
                best.copy_from_slice(&rotations);
            }
            if error < 1e-7 {
                break;
            }
        }

        let mut locals = input.locals.clone();
        let mut world = parent;
        for ((indices, link), delta) in self.path.windows(2).zip(links).zip(best) {
            let local = (link.bind * delta).normalize();
            locals[indices[0]].rotation = local.as_quat();
            let offset = &mut locals[indices[1]].translation;
            *offset = (offset.as_dvec3() * reach.stretch).as_vec3();
            world = (world * local).normalize();
        }
        let bind = self.skeleton.joints()[tip]
            .bind
            .rotation
            .as_dquat()
            .normalize();
        let local = target
            .rotation
            .map_or(input.locals[tip].rotation.as_dquat(), |q| {
                world.conjugate() * q.as_dquat()
            });
        let tip_rotation = bind * self.limits[n].project((bind.conjugate() * local).normalize());
        locals[tip].rotation = tip_rotation.as_quat();
        let pose = self.skeleton.pose(&locals)?;
        let position_error = pose.global[tip]
            .w_axis
            .truncate()
            .as_dvec3()
            .distance(target.position.as_dvec3());
        let rotation_error = target.rotation.map(|q| {
            let difference = q.as_dquat().conjugate() * world * tip_rotation;
            2. * difference.xyz().length().atan2(difference.w.abs())
        });
        Ok(IkSolution {
            pose,
            position_error,
            rotation_error,
            iterations,
        })
    }
}

// Accept a step only when it improves the endpoint distance. Updating
// the current tip from distal to proximal leaves all earlier joint frames
// valid during the cyclic pass, so each sweep is linear in chain length.
fn refine(
    links: &mut [Link],
    rotations: &mut [DQuat],
    trial: &mut [DQuat],
    parent: DQuat,
    goal: DVec3,
) -> (usize, f64) {
    let mut iterations = 0;
    let mut end = forward(links, rotations, parent);
    for _ in 0..64 {
        let distance = end.distance(goal);
        if distance < 1e-7 {
            break;
        }
        iterations += 1;
        // A simultaneous step helps near extension. A cyclic pass
        // also handles hard stops where the Jacobian loses rank.
        damped_step(links, rotations, end, goal, trial);
        let proposed = forward(links, trial, parent);
        if proposed.distance(goal) < distance {
            rotations.copy_from_slice(trial);
            end = proposed;
        } else {
            end = forward(links, rotations, parent);
        }
        for (link, q) in links.iter().zip(rotations.iter_mut()).rev() {
            let local = link.frame.conjugate();
            let from = local * (end - link.pivot);
            let next = link.aim(*q, from, local * (goal - link.pivot));
            let point = link.pivot + link.frame * (next * q.conjugate() * from);
            if point.distance_squared(goal) < end.distance_squared(goal) {
                *q = next;
                end = point;
            }
        }
        end = forward(links, rotations, parent);
        if distance - end.distance(goal) <= 1e-13 {
            break;
        }
    }
    (iterations, end.distance(goal))
}

/// A link rotates in its parent orientation composed with its bind rotation.
/// The pivot and frame are refreshed in each forward pass.
struct Link {
    bind: DQuat,
    offset: DVec3,
    limit: JointLimit,
    pivot: DVec3,
    frame: DQuat,
}

impl Link {
    fn aim(&self, q: DQuat, from: DVec3, to: DVec3) -> DQuat {
        if self.limit.swing == 0. {
            let axis = self.limit.axis;
            let a = from.reject_from_normalized(axis);
            let b = to.reject_from_normalized(axis);
            if a.length_squared() < 1e-24 || b.length_squared() < 1e-24 {
                return q;
            }
            let angle = axis.dot(a.cross(b)).atan2(a.dot(b));
            self.limit.project(DQuat::from_axis_angle(axis, angle) * q)
        } else if let (Some(a), Some(b)) = (from.try_normalize(), to.try_normalize()) {
            self.limit
                .project((DQuat::from_rotation_arc(a, b) * q).normalize())
        } else {
            q
        }
    }
}

fn forward(links: &mut [Link], rotations: &[DQuat], mut world: DQuat) -> DVec3 {
    let mut end = DVec3::ZERO;
    for (link, &delta) in links.iter_mut().zip(rotations) {
        link.pivot = end;
        link.frame = world * link.bind;
        world = (link.frame * delta).normalize();
        end += world * link.offset;
    }
    end
}

// Damped least squares. Accumulate J Jᵀ directly as a 3×3 matrix. Each
// hinge contributes one column axis × lever. For a ball joint all three
// columns together contribute |lever|² I - lever leverᵀ.
fn damped_step(links: &[Link], rotations: &[DQuat], end: DVec3, goal: DVec3, trial: &mut [DQuat]) {
    let outer = |v: DVec3| DMat3::from_cols(v * v.x, v * v.y, v * v.z);
    let damping = (end.distance(goal) * 0.3).clamp(1e-4, 0.15);
    let mut matrix = DMat3::IDENTITY * (damping * damping);
    for link in links {
        let lever = end - link.pivot;
        matrix += if link.limit.swing == 0. {
            if link.limit.fixed() {
                continue;
            }
            outer((link.frame * link.limit.axis).cross(lever))
        } else {
            DMat3::IDENTITY * lever.length_squared() - outer(lever)
        };
    }
    let step = matrix.inverse() * (goal - end);
    for ((link, &q), candidate) in links.iter().zip(rotations).zip(trial) {
        let mut turn = link.frame.conjugate() * (end - link.pivot).cross(step);
        if link.limit.swing == 0. {
            turn = turn.project_onto_normalized(link.limit.axis);
        }
        let delta = DQuat::from_scaled_axis(turn.clamp_length_max(0.5));
        *candidate = link.limit.project((delta * q).normalize());
    }
}

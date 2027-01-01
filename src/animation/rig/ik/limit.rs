use super::IkError;
use glam::{DQuat, DVec3, Quat, Vec3};
use std::f64::consts::{PI, TAU};

/// An angular range in the joint's bind frame, in radians.
///
/// The relative rotation is `bind.rotation.inverse() * local.rotation`.
/// Its twist turns about the specified axis, then its swing tilts that
/// axis inside a circular cone. The axis need not be normalized.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointLimit {
    pub(super) axis: DVec3,
    pub(super) swing: f64,
    min: f64,
    max: f64,
}

impl JointLimit {
    /// Keep the bind rotation. Translation and scale are unaffected.
    pub const LOCKED: Self = Self {
        axis: DVec3::X,
        swing: 0.,
        min: 0.,
        max: 0.,
    };
    /// Allow all rotations.
    pub const FREE: Self = Self {
        axis: DVec3::X,
        swing: PI,
        min: -PI,
        max: PI,
    };

    /// Allow only rotation around `axis`, within a closed interval in [-π, π].
    pub fn hinge(axis: Vec3, min: f32, max: f32) -> Result<Self, IkError> {
        Self::swing_twist(axis, 0., min, max)
    }

    /// Bound swing to a half-angle in [0, π] and independently limit twist
    /// to a closed interval in [-π, π].
    pub fn swing_twist(axis: Vec3, swing: f32, min: f32, max: f32) -> Result<Self, IkError> {
        let pi = std::f32::consts::PI;
        if !(0.0..=pi).contains(&swing) || !(-pi..=pi).contains(&min) || !(min..=pi).contains(&max)
        {
            return Err(IkError::Limit);
        }
        let axis = axis.as_dvec3().try_normalize().ok_or(IkError::Limit)?;
        Ok(Self {
            axis,
            swing: f64::from(swing).min(PI),
            min: f64::from(min).clamp(-PI, PI),
            max: f64::from(max).min(PI),
        })
    }

    /// Constrain a normalized bind-relative rotation. Useful for FK controls.
    pub fn constrain(self, relative: Quat) -> Result<Quat, IkError> {
        if !relative.is_normalized() {
            return Err(IkError::Target);
        }
        Ok(self.project(relative.as_dquat().normalize()).as_quat())
    }

    pub(super) fn fixed(self) -> bool {
        self.swing == 0. && self.min == self.max
    }

    pub(super) fn bend(self) -> DQuat {
        let angle = if self.max >= -self.min {
            self.max
        } else {
            self.min
        };
        self.twist((angle * 0.5).clamp(-0.8, 0.8))
    }

    fn twist(self, angle: f64) -> DQuat {
        // Compare distances around the circle. +179 degrees can be closer
        // to a negative stop than to a positive one.
        let angle = (angle + PI).rem_euclid(TAU) - PI;
        let bounded = if (self.min..=self.max).contains(&angle) {
            angle
        } else if (angle - self.min).cos() >= (angle - self.max).cos() {
            self.min
        } else {
            self.max
        };
        DQuat::from_axis_angle(self.axis, bounded)
    }

    pub(super) fn project(self, q: DQuat) -> DQuat {
        if self.swing == PI && self.min == -PI && self.max == PI {
            return q;
        }
        let dot = self.axis.dot(q.xyz());
        let norm = dot.hypot(q.w);
        let (twist, swing) = if norm < 1e-7 {
            // At a 180-degree perpendicular swing, twist is indeterminate.
            // Any allowed twist yields the same pose after reorienting
            // the swing axis. Avoid accumulating spin on repeated clamps.
            if self.swing == PI {
                return q;
            }
            // Inside a narrower cone choose zero twist before clamping
            // and the same swing axis for q and -q.
            let mut v = q.xyz().reject_from_normalized(self.axis).normalize();
            let major = v.abs().max_position();
            if v[major] < 0. {
                v = -v;
            }
            (self.twist(0.), DQuat::from_axis_angle(v, PI))
        } else {
            let unit =
                DQuat::from_xyzw(self.axis.x * dot, self.axis.y * dot, self.axis.z * dot, q.w)
                    / norm;
            (self.twist(2. * dot.atan2(q.w)), q * unit.conjugate())
        };
        if self.swing == 0. {
            return twist;
        }
        let v = swing.xyz();
        let angle = 2. * v.length().atan2(swing.w);
        let swing = if angle > self.swing {
            DQuat::from_axis_angle(v.normalize(), self.swing)
        } else {
            swing
        };
        (swing * twist).normalize()
    }
}

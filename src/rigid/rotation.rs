//! A continuous extension of the free-flight angular midpoint integrator.
//! Evaluate the same conserved world angular momentum at every trial time.
//! All derivatives are with respect to the normalized sweep interval.
use super::{Body, Shape, World, dynamics};
use crate::simulation::ccd::curve::Point;
use glam::{DMat3, DQuat, DVec3, Vec3};

#[derive(Clone, Copy)]
pub(super) struct Pose {
    pub center: DVec3,
    pub rotation: DQuat,
    linear: DVec3,
    spin: DVec3,
}
impl Pose {
    pub fn point(self, p: DVec3) -> Point {
        let offset = self.rotation * p;
        Point {
            position: self.center + offset,
            velocity: self.linear + self.spin.cross(offset),
        }
    }
    pub fn local(self, p: DVec3) -> DVec3 {
        self.rotation.conjugate() * (p - self.center)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Path {
    pub start: Pose,
    pub gravity: DVec3,
    pub speed: f64,
    pub curvature: f64,
    momentum: DVec3,
    inverse: DMat3,
}

impl Path {
    pub fn new(world: &World, body: Body, gravity: Vec3, dt: f32) -> Self {
        let h = f64::from(dt);
        let rotation = body.rotation.as_dquat().normalize();
        let spin = if matches!(body.shape, Shape::Sphere { .. }) {
            DVec3::ZERO
        } else {
            body.angular_velocity.as_dvec3() * h
        };
        let start = Pose {
            center: body.position.as_dvec3(),
            rotation,
            linear: body.velocity.as_dvec3() * h,
            spin,
        };
        let mut path = Self {
            start,
            gravity: gravity.as_dvec3() * (h * h),
            speed: spin.length(),
            curvature: spin.length_squared(),
            momentum: DVec3::ZERO,
            inverse: DMat3::ZERO,
        };
        if body.mass == 0. || spin == DVec3::ZERO {
            return path;
        }
        let basis = DMat3::from_quat(rotation);
        let inv = basis * dynamics::inverse_inertia(world, body).as_dmat3() * basis.transpose();
        let momentum = inv.inverse() * spin;
        let half = 0.5 * spin.length();
        let op =
            inv.x_axis.length_squared() + inv.y_axis.length_squared() + inv.z_axis.length_squared();
        let variation = op.sqrt() * (spin * 0.5).cross(momentum).length();
        if variation > 0. {
            path.momentum = momentum;
            path.inverse = inv;
            // H(t)=R(t)H(0)R(t)^T. Differentiate H(t)L using the
            // constant half-spin generator. R(t) preserves lengths.
            // For the exponential map, ||R''|| <= |φ'|² + |φ''|.
            path.speed += variation * (2. + half);
            path.curvature = path.speed.powi(2) + variation * (2. + 5. * half + half * half);
        }
        path
    }

    pub fn at(&self, t: f64) -> Pose {
        if t == 0. {
            return self.start;
        }
        let mut spin = self.start.spin;
        let mut derivative = DVec3::ZERO;
        if self.momentum != DVec3::ZERO {
            let axis = self.start.spin * 0.5;
            let half = DQuat::from_scaled_axis(axis * t);
            let apply = |p| half * (self.inverse * (half.conjugate() * p));
            spin = apply(self.momentum);
            derivative = axis.cross(spin) - apply(axis.cross(self.momentum));
        }
        let phi = spin * t;
        let theta = phi.length();
        let mut rate = spin + t * derivative;
        // Left Jacobian of exp(phi) gives the exact spatial angular
        // derivative of the midpoint orientation at this trial time.
        if theta > 1e-9 && derivative != DVec3::ZERO {
            let axis = phi / theta;
            let cross = axis.cross(rate);
            rate += cross * ((1. - theta.cos()) / theta)
                + axis.cross(cross) * (1. - theta.sin() / theta);
        }
        Pose {
            center: self.start.center + (self.start.linear + self.gravity * (0.5 * t)) * t,
            linear: self.start.linear + self.gravity * t,
            rotation: DQuat::from_scaled_axis(phi) * self.start.rotation,
            spin: rate,
        }
    }

    pub fn acceleration(&self, radius: f64, n: DVec3) -> f64 {
        // A steady rotor cannot accelerate along its own axis. This
        // matters at the micron-scale gap between a blade and its shroud.
        let curvature = if self.momentum == DVec3::ZERO {
            n.cross(self.start.spin).length() * self.speed
        } else {
            self.curvature
        };
        self.gravity.dot(n).abs() + radius * curvature
    }

    /// A coordinate in the target's rotating frame also picks up its
    /// centripetal and Coriolis terms. Divide by eight to bound deviation
    /// from the secant on the full normalized interval.
    pub fn deviation(&self, target: &Path, radius: f64) -> f64 {
        let g = (self.gravity - target.gravity).length();
        let speed = (self.start.linear - target.start.linear).length() + g;
        let reach = self.start.center.distance(target.start.center) + speed + radius;
        (g + self.curvature * radius
            + target.curvature * reach
            + 2. * target.speed * (speed + self.speed * radius))
            / 8.
    }
}

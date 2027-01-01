use super::super::algebra;
use super::{Model, RollingCamera, RollingError};
use crate::tracking::Pin;
use glam::{DQuat, DVec2, DVec3};

/// Midpoint pose and rates estimated from calibrated observations.
#[derive(Clone, Debug)]
pub struct RollingSolution {
    pub camera: RollingCamera,
    /// Per-input acceptance mask after implicit scan-time reprojection.
    pub inliers: Vec<bool>,
    /// Root mean square pixel error of the accepted observations.
    pub rms: f64,
    pub updates: usize,
}

#[derive(Clone, Copy)]
struct Measurement {
    world: DVec3,
    raw: DVec2,
    time: f64,
    index: usize,
}

// Jacobian of exp(spin * t), transposed onto the world rotation gradient.
// The series avoids cancellation for near-zero angular velocities.
fn spin_gradient(omega: DVec3, gradient: DVec3) -> DVec3 {
    let theta2 = omega.length_squared();
    let (a, b) = if theta2 < 1e-7 {
        (0.5 - theta2 / 24., 1. / 6. - theta2 / 120.)
    } else {
        let theta = theta2.sqrt();
        (
            (1. - theta.cos()) / theta2,
            (theta - theta.sin()) / (theta * theta2),
        )
    };
    let cross = omega.cross(gradient);
    gradient - cross * a + omega.cross(cross) * b
}

struct Equations {
    a: [f64; 144],
    b: [f64; 12],
    cost: f64,
}

impl Equations {
    fn add(&mut self, groups: [DVec3; 4], residual: f64, weight: f64) {
        let row: [f64; 12] = std::array::from_fn(|i| groups[i / 3][i % 3]);
        for (i, &u) in row.iter().enumerate() {
            let factor = weight * u;
            self.b[i] += factor * residual;
            for (j, &v) in row[..=i].iter().enumerate() {
                self.a[i * 12 + j] += factor * v;
            }
        }
    }

    fn solve(&self, lambda: f64, motion: bool) -> Option<[f64; 12]> {
        let mut a = self.a;
        let mut b = self.b;
        if !motion {
            for i in 6..12 {
                a[i * 12..(i + 1) * 12].fill(0.);
                a[i * 13] = 1.;
                b[i] = 0.;
            }
        }
        // Normalize translation and rotation columns separately so a CAD
        // model can use millimeters or meters without changing the damping.
        let scale: [f64; 12] = std::array::from_fn(|i| a[i * 13].sqrt());
        if scale.iter().any(|s| !s.is_normal()) {
            return None;
        }
        for i in 0..12 {
            for j in 0..=i {
                a[i * 12 + j] /= scale[i] * scale[j];
            }
            a[i * 13] += lambda;
            b[i] /= scale[i];
        }
        if !algebra::solve(&mut a, &mut b) || (0..12).any(|i| a[i * 13] < 1e-5) {
            return None;
        }
        Some(std::array::from_fn(|i| b[i] / scale[i]))
    }
}

impl Model {
    fn update(self, d: [f64; 12]) -> Self {
        let v = |i| DVec3::from_slice(&d[i..i + 3]);
        Self {
            eye: self.eye + v(0),
            rotation: (DQuat::from_scaled_axis(v(3)) * self.rotation).normalize(),
            travel: self.travel + v(6),
            spin: self.spin + v(9),
        }
    }
}

impl RollingCamera {
    /// Jointly fit the midpoint pose and two three-axis motion rates. Pins
    /// use normalized **raw** UVs from the top left. Supply at least ten
    /// trustworthy points spread across depth and the sensor's scan axis.
    /// Start near the desired pose. Readout duration and intrinsics are held
    /// fixed. For an externally measured motion use [Self::refine_pose].
    pub fn refine(&self, pins: &[Pin]) -> Result<RollingSolution, RollingError> {
        if self.shutter.readout_seconds <= 0. {
            return Err(RollingError::Input);
        }
        self.fit(pins, true)
    }

    /// Fit only the midpoint pose while keeping the supplied motion rates.
    /// At least six reliable pins are required. Also works at zero readout.
    pub fn refine_pose(&self, pins: &[Pin]) -> Result<RollingSolution, RollingError> {
        self.fit(pins, false)
    }

    fn equations(
        &self,
        model: Model,
        pins: &[Measurement],
        radius: Option<f64>,
    ) -> Option<Equations> {
        let mut eq = Equations {
            a: [0.; 144],
            b: [0.; 12],
            cost: 0.,
        };
        for &m in pins {
            let pose = model.at(m.time);
            let delta = m.world - pose.eye;
            let local = pose.rotation.conjugate() * delta;
            let observation = self.observed(local)?;
            let residual = m.raw - observation.pixel;
            let squared = residual.length_squared();
            let weight = if let Some(r) = radius {
                let ratio = squared / (r * r);
                eq.cost += r * r * ratio.ln_1p();
                1. / (1. + ratio)
            } else {
                eq.cost += squared;
                1.
            };
            // The measured sensor line gives the exposure time directly.
            // This avoids nesting an implicit time solve in each LM step.
            let xy = local.truncate() / local.z;
            for axis in 0..2 {
                let grad = observation.derivative.row(axis);
                let world = pose.rotation * (grad.extend(-grad.dot(xy)) / local.z);
                let angular = world.cross(delta);
                let mid = pose.turn.conjugate() * angular;
                let spin = spin_gradient(model.spin * m.time, angular) * m.time;
                eq.add([-world, mid, -world * m.time, spin], residual[axis], weight);
            }
        }
        Some(eq)
    }

    fn fit(&self, pins: &[Pin], motion: bool) -> Result<RollingSolution, RollingError> {
        let mut measurements = Vec::with_capacity(pins.len());
        for (index, pin) in pins.iter().enumerate() {
            if !pin.point.is_finite()
                || !pin.uv.is_finite()
                || pin.uv.min_element() < 0.
                || pin.uv.max_element() > 1.
            {
                return Err(RollingError::Input);
            }
            let raw = pin.uv.as_dvec2() * self.size;
            let time = self.time(raw);
            let world = pin.point.as_dvec3();
            let pose = self.model.at(time);
            if self
                .observed(pose.rotation.conjugate() * (world - pose.eye))
                .is_some()
            {
                measurements.push(Measurement {
                    world,
                    raw,
                    time,
                    index,
                });
            }
        }
        let minimum = if motion { 10 } else { 6 };
        let supported = |set: &[Measurement]| {
            let lo = set.iter().map(|m| m.time).fold(0.5, f64::min);
            let hi = set.iter().map(|m| m.time).fold(-0.5, f64::max);
            set.len() >= minimum && set.len() * 2 >= pins.len() && (!motion || hi - lo >= 0.25)
        };
        if !supported(&measurements) {
            return Err(RollingError::Support);
        }
        let mut camera = *self;
        let mut updates = 0;
        let mut active = measurements.clone();
        for radius in [Some(16.), Some(4.), Some(1.5), None] {
            if radius.is_none() {
                active.retain(|m| {
                    camera
                        .project_raw(m.world, false)
                        .is_some_and(|p| p.distance(m.raw) <= 2.5)
                });
                if !supported(&active) {
                    return Err(RollingError::Support);
                }
            }
            let mut eq = self
                .equations(camera.model, &active, radius)
                .ok_or(RollingError::Degenerate)?;
            let mut damping = 1e-3;
            for _ in 0..45 {
                let step = eq.solve(damping, motion).ok_or(RollingError::Degenerate)?;
                let model = camera.model.update(step);
                if model.valid()
                    && let Some(next) = self.equations(model, &active, radius)
                    && next.cost < eq.cost
                {
                    let gain = eq.cost - next.cost;
                    camera.model = model;
                    eq = next;
                    updates += 1;
                    if gain <= 1e-12 * (1. + eq.cost) {
                        break;
                    }
                    damping = (damping * 0.25).max(1e-10);
                } else {
                    damping *= 10.;
                    if damping > 1e7 {
                        break;
                    }
                }
            }
        }
        let mut inliers = vec![false; pins.len()];
        let mut squared = 0.;
        measurements.retain(|m| {
            let Some(p) = camera.project_raw(m.world, false) else {
                return false;
            };
            let d = p.distance_squared(m.raw);
            if d > 2.5 * 2.5 {
                return false;
            }
            inliers[m.index] = true;
            squared += d;
            true
        });
        if !supported(&measurements) {
            return Err(RollingError::Support);
        }
        self.equations(camera.model, &measurements, None)
            .and_then(|eq| eq.solve(0., motion))
            .ok_or(RollingError::Degenerate)?;
        if !camera.midpoint().is_valid() {
            return Err(RollingError::Degenerate);
        }
        Ok(RollingSolution {
            camera,
            inliers,
            rms: (squared / measurements.len() as f64).sqrt(),
            updates,
        })
    }
}

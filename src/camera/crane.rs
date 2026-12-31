//! Fixed-prime moves based on Bloodshot's scene/camera/crane3d.blood.

use std::f32::consts::PI;

use glam::Vec3;

use super::{Camera, Projection, boom};

/// A camera move described by the subject and the height of the frame at that point.
/// Yaw and tilt are unwrapped radians, with positive tilt looking down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crane {
    pub aim: Vec3,
    pub height: f32,
    pub yaw: f32,
    pub tilt: f32,
    pub pupil: f32,
    /// Distance to pull focus toward the camera from the aim plane.
    pub lead: f32,
}

impl Default for Crane {
    fn default() -> Self {
        Self {
            aim: Vec3::ZERO,
            height: 1.0,
            yaw: 0.0,
            tilt: 0.0,
            pupil: 0.0,
            lead: 0.0,
        }
    }
}

fn positive(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(1e-6, 1e12)
    } else {
        1e-6
    }
}

impl Crane {
    /// Interpolate magnification geometrically. Coupling lateral motion to frame height
    /// keeps an off-axis detail pinned during a push on the subject plane.
    #[must_use]
    pub fn ride(self, end: Self, progress: f32) -> Self {
        let a = Self {
            height: positive(self.height),
            ..self
        };
        let b = Self {
            height: positive(end.height),
            ..end
        };
        if progress.is_nan() || progress <= 0.0 {
            return a;
        }
        if progress >= 1.0 {
            return b;
        }
        let from = f64::from(a.height);
        let ratio = f64::from(b.height) / from;
        let height = (from * ratio.powf(f64::from(progress))) as f32;
        let span = b.height - a.height;
        let track = if span.abs() < 0.001 * a.height {
            progress
        } else {
            (height - a.height) / span
        };
        let mix = |x: f32, y: f32| x + (y - x) * progress;
        Self {
            aim: a.aim.lerp(b.aim, track),
            height,
            yaw: mix(a.yaw, b.yaw),
            tilt: mix(a.tilt, b.tilt),
            pupil: mix(a.pupil, b.pupil),
            lead: mix(a.lead, b.lead),
        }
    }

    /// Solve the thin-lens conjugate distance including extension at macro scales.
    /// All lengths, including the sensor and focal length, use the same scene unit.
    pub fn prime(self, sensor_height: f32, focal_length: f32) -> Camera {
        let height = positive(self.height);
        let sensor = positive(sensor_height);
        let reach = positive(focal_length) * (1.0 + height / sensor);
        let direction = boom(self.yaw, self.tilt);
        let right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin());
        Camera {
            eye: self.aim + direction * reach,
            target: self.aim,
            up: direction.cross(right),
            near: reach * 0.001,
            far: reach * 100.0,
            projection: Projection::Perspective {
                fov_y: 2.0 * (height * 0.5).atan2(reach),
            },
            lens_radius: self.pupil,
            focus_distance: Some(reach - self.lead),
        }
    }
}

/// Integrated cosine velocity ramps around a constant-speed middle section.
/// All time arguments use the same units, e.g. fractional frame numbers.
pub fn crane_travel(t: f32, start: f32, end: f32, ramp: f32) -> f32 {
    if t <= start {
        return 0.0;
    }
    if t >= end {
        return 1.0;
    }
    let duration = end - start;
    let ramp = ramp.min(0.5 * duration);
    let elapsed = t - start;
    if ramp <= 0.0 {
        return elapsed / duration;
    }
    let near = elapsed.min(duration - elapsed);
    let area = if near < ramp {
        0.5 * (near - ramp / PI * (near * PI / ramp).sin())
    } else {
        near - 0.5 * ramp
    };
    let progress = area / (duration - ramp);
    if elapsed < 0.5 * duration {
        progress
    } else {
        1.0 - progress
    }
}

/// Two critically damped springs in series, reaching half travel at `halfway`.
/// Warp time toward the end so the camera comes to rest on a finite interval.
pub fn crane_spring(t: f32, start: f32, halfway: f32, end: f32) -> f32 {
    if t <= start {
        return 0.0;
    }
    if t >= end {
        return 1.0;
    }
    let span = f64::from(end) - f64::from(start);
    let u = (f64::from(t) - f64::from(start)) / span;
    let mid = if halfway > start && halfway < end {
        (f64::from(halfway) - f64::from(start)) / span
    } else {
        0.5
    };
    // Root of exp(-x) * (1 + x + x²/2 + x³/6) = 1/2.
    let x = 3.67206074885 * (1.0 - mid.powi(3)) * u / (mid * (1.0 - u.powi(3)));
    if x >= 32.0 {
        return 1.0;
    }
    (1.0 - (1.0 + x * (1.0 + x * (0.5 + x / 6.0))) * (-x).exp()).clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_prime_keeps_inlay_on_left_third() {
        let pin = Vec3::Y;
        let wide = Crane {
            aim: Vec3::new(3.0, 1.0, 0.0),
            height: 12.0,
            ..Crane::default()
        };
        let close = Crane {
            aim: Vec3::new(0.125, 1.0, 0.0),
            height: 0.5,
            ..wide
        };
        for tick in 0..81 {
            let u = crane_travel(tick as f32 * 0.25, 1.0, 19.0, 6.0);
            let camera = wide.ride(close, u).prime(1.0, 2.0);
            assert!(camera.is_valid());
            let ndc = camera.view_projection(1.5).project_point3(pin);
            assert!((ndc.x + 1.0 / 3.0).abs() < 1e-5);
            assert!(ndc.y.abs() < 1e-5);
            assert_eq!(camera.focus_distance, Some(camera.eye.z));
        }
    }

    #[test]
    fn spring_has_exact_marks_and_no_backtracking() {
        for mid in [31.0, 62.0, 105.0] {
            let sample = |t| crane_spring(t, 12.0, mid, 132.0);
            assert_eq!(sample(12.0), 0.0);
            assert_eq!(sample(132.0), 1.0);
            assert!((sample(mid) - 0.5).abs() < 1e-6);
            for tick in 0..480 {
                let t = 12.0 + 0.25 * tick as f32;
                assert!(sample(t) <= sample(t + 0.25));
            }
        }
    }
}

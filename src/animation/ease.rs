//! Temporal handles use the adjacent interval's duration and property units.
//! Curves are compiled once, leaving just the time inversion at playback.
use super::{Interpolate, Keyframe};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Handle {
    #[default]
    Linear,
    /// Influence in percent, clamped to 0.1–100. Speed is in units per
    /// second, signed for scalar channels and nonnegative for motion.
    Velocity { influence: f32, speed: f32 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Ease {
    #[default]
    Linear,
    /// Keep this value until the next key. Incoming interpolation is linear.
    Hold,
    /// Zero velocity on both sides, with one-third influence.
    Smooth,
    /// Shape-preserving harmonic mean of the neighboring slopes.
    AutoBezier,
    Bezier {
        incoming: Handle,
        outgoing: Handle,
    },
}

impl Ease {
    pub fn continuous_bezier(speed: f32, in_pct: f32, out_pct: f32) -> Self {
        Self::Bezier {
            incoming: Handle::Velocity {
                speed,
                influence: in_pct,
            },
            outgoing: Handle::Velocity {
                speed,
                influence: out_pct,
            },
        }
    }

    pub(super) fn is_valid(self) -> bool {
        match self {
            Self::Bezier { incoming, outgoing } => {
                [incoming, outgoing].into_iter().all(|h| match h {
                    Handle::Linear => true,
                    Handle::Velocity { influence, speed } => {
                        influence.is_finite() && speed.is_finite()
                    }
                })
            }
            _ => true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Curve {
    Hold,
    Linear,
    Cubic {
        a: f64,
        b: f64,
        rise: f64,
        fall: f64,
    },
}

fn auto_speed<T>(keys: &[Keyframe<T>], deltas: &[f64], i: usize) -> f64 {
    let seconds = |j: usize| (keys[j + 1].time - keys[j].time).as_secs_f64();
    if i == 0 {
        return deltas[0] / seconds(0);
    }
    if keys[i - 1].ease == Ease::Hold {
        return 0.0;
    }
    let h0 = seconds(i - 1);
    let v0 = deltas[i - 1] / h0;
    if i == deltas.len() {
        return v0;
    }
    let h1 = seconds(i);
    let v1 = deltas[i] / h1;
    if v0 * v1 <= 0.0 {
        return 0.0;
    }
    let w0 = 2.0 * h1 + h0;
    let w1 = h1 + 2.0 * h0;
    (w0 + w1) / (w0 / v0 + w1 / v1)
}

impl Curve {
    pub(super) fn compile<T: Interpolate>(
        keys: &[Keyframe<T>],
        deltas: &[f64],
        index: usize,
    ) -> Self {
        let start = &keys[index];
        let end = &keys[index + 1];
        let delta = deltas[index];
        if start.ease == Ease::Hold || (T::SPATIAL && delta == 0.0) {
            return Self::Hold;
        }
        if start.ease == Ease::Linear && matches!(end.ease, Ease::Linear | Ease::Hold) {
            return Self::Linear;
        }

        let dt = (end.time - start.time).as_secs_f64();
        let handle = |i: usize| {
            let side = match keys[i].ease {
                Ease::AutoBezier => return (1. / 3., auto_speed(keys, deltas, i) * dt / 3.),
                Ease::Smooth => return (1. / 3., 0.0),
                Ease::Bezier { incoming, outgoing } => {
                    if i == index {
                        outgoing
                    } else {
                        incoming
                    }
                }
                _ => Handle::Linear,
            };
            match side {
                Handle::Linear => (1. / 3., delta / 3.),
                Handle::Velocity { influence, speed } => {
                    let x = f64::from(influence.clamp(0.1, 100.0)) / 100.0;
                    let travel = f64::from(speed) * dt;
                    if T::SPATIAL && travel < 0.0 {
                        (x, 0.0)
                    } else if T::SPATIAL && travel * x > delta {
                        (delta / travel, delta)
                    } else {
                        (x, travel * x)
                    }
                }
            }
        };
        let (a, rise) = handle(index);
        let (b, fall) = handle(index + 1);
        Self::Cubic { a, b, rise, fall }
    }

    /// Distance and velocity. Reflect the second half around the midpoint
    /// to preserve differences as small as one nanosecond near either key.
    pub(super) fn sample(self, elapsed: u128, left: u128, delta: f64) -> (f64, f64) {
        let duration = (elapsed + left) as f64;
        let hz = 1e9 / duration;
        match self {
            Self::Hold => (0.0, 0.0),
            Self::Linear => (delta * (elapsed as f64 / duration), delta * hz),
            Self::Cubic { a, b, rise, fall } => {
                let (t, s) = if elapsed <= left {
                    let z = parameter(elapsed, left, a, b);
                    (z, 1.0 - z)
                } else {
                    let z = parameter(left, elapsed, b, a);
                    (1.0 - z, z)
                };
                let distance =
                    delta * t * t * (1.0 + 2.0 * s) + 3.0 * s * t * (s * rise - t * fall);
                let dy = s * s * rise + 2.0 * s * t * (delta - rise - fall) + t * t * fall;
                let dx = if a == 1.0 && b == 1.0 {
                    (s - t).powi(2)
                } else {
                    s * s * a + 2.0 * s * t * (1.0 - a - b) + t * t * b
                };
                let speed = if dx > 0.0 {
                    dy * hz / dx
                } else if rise == delta && fall == delta {
                    delta * hz
                } else {
                    let limit = 64.0 * delta.abs().max(rise.abs()).max(fall.abs()) * hz;
                    limit.copysign(if dy != 0.0 { dy } else { fall - rise })
                };
                (distance, speed)
            }
        }
    }
}

// Invert the monotonically increasing time coordinate. Safeguard Newton
// steps with bisection near vertical tangents.
fn parameter(near: u128, far: u128, a: f64, b: f64) -> f64 {
    if near == 0 {
        return 0.0;
    }
    let duration = (near + far) as f64;
    let u = near as f64 / duration;
    if a == 1.0 && b == 1.0 {
        let r = ((far - near) as f64 / duration).cbrt();
        return u / (1.0 + r + r * r);
    }
    if a == 1. / 3. && b == 1. / 3. {
        return u;
    }
    let (mut lo, mut hi, mut t) = (0.0, 1.0, u);
    for _ in 0..48 {
        let s = 1.0 - t;
        let miss = t * (3.0 * s * (s * a + t * (1.0 - b)) + t * t) - u;
        if miss.abs() <= 1e-15 * u {
            break;
        }
        if miss < 0.0 {
            lo = t;
        } else {
            hi = t;
        }
        let dx = 3.0 * (s * s * a + 2.0 * s * t * (1.0 - a - b) + t * t * b);
        let next = t - miss / dx;
        t = if lo < next && next < hi {
            next
        } else {
            (lo + hi) * 0.5
        };
    }
    t
}

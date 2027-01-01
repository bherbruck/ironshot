//! Deterministic, random-access animation.
//!
//! ```
//! use ironshot::animation::{Channel, Ease, FrameRate, Keyframe};
//! use std::time::Duration;
//!
//! let fps = FrameRate::new(60, 1)?;
//! let height = Channel::new([
//!     Keyframe::new(Duration::ZERO, 0.0_f32).with_ease(Ease::Smooth),
//!     Keyframe::new(Duration::from_secs(1), 10.0).with_ease(Ease::Smooth),
//! ])?;
//! assert_eq!(height.sample(fps.time(30)), 5.0);
//! # Ok::<(), ironshot::animation::AnimationError>(())
//! ```

mod ease;
mod path;
pub mod rig;
pub mod speech;
#[cfg(test)]
mod tests;
mod time;
pub mod viseme;

pub use ease::{Ease, Handle};
pub use path::{MotionPath, Tangents};
pub use time::{FrameRate, Shutter, ShutterKernel, ease_window, ramp, smoother};

use crate::Transform;
use ease::Curve;
use glam::{Quat, Vec3};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AnimationError {
    #[error("frame rate must be between 1 and 240 fps with a nonzero denominator")]
    InvalidRate,
    #[error("shutter requires 1 to 16 taps and an angle of 0 to 360 degrees")]
    InvalidShutter,
    #[error("an animation channel requires at least one key")]
    EmptyChannel,
    #[error("invalid key at {0:?}, expected finite values and handles with unit rotations")]
    InvalidKey(Duration),
}

/// Values a channel can interpolate. Spatial channels use nonnegative
/// distances and bounded travel. Scalars allow signed deltas and overshoot.
pub trait Interpolate: Copy {
    const SPATIAL: bool = true;
    fn is_valid(self) -> bool;
    fn delta(self, end: Self) -> f64;
    /// Advance by `distance` in the units of `delta`, which may be signed.
    fn advance(self, end: Self, distance: f64, delta: f64) -> Self;
}

fn finite_f32(x: f64) -> f32 {
    x.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32
}

impl Interpolate for f32 {
    const SPATIAL: bool = false;
    fn is_valid(self) -> bool {
        self.is_finite()
    }
    fn delta(self, end: Self) -> f64 {
        f64::from(end) - f64::from(self)
    }
    fn advance(self, _: Self, distance: f64, _: f64) -> Self {
        finite_f32(f64::from(self) + distance)
    }
}

impl Interpolate for Vec3 {
    fn is_valid(self) -> bool {
        self.is_finite()
    }
    fn delta(self, end: Self) -> f64 {
        self.as_dvec3().distance(end.as_dvec3())
    }
    fn advance(self, end: Self, distance: f64, delta: f64) -> Self {
        self.as_dvec3()
            .lerp(end.as_dvec3(), distance / delta)
            .as_vec3()
    }
}

impl Interpolate for Quat {
    fn is_valid(self) -> bool {
        self.is_normalized()
    }
    fn delta(self, end: Self) -> f64 {
        // Measure the shortest arc via chord length, retaining tiny angles.
        let d = if self.dot(end) < 0.0 {
            self + end
        } else {
            self - end
        };
        4.0 * (f64::from(d.length()) * 0.5).asin()
    }
    fn advance(self, end: Self, distance: f64, delta: f64) -> Self {
        self.slerp(end, (distance / delta) as f32).normalize()
    }
}

/// Transform channels apply a shared fraction to translation, shortest-arc
/// rotation and scale. Use separate channels for independent velocities.
/// The combined speed metric weights scene units, radians and scale equally.
impl Interpolate for Transform {
    fn is_valid(self) -> bool {
        self.translation.is_valid() && self.rotation.is_valid() && self.scale.is_valid()
    }
    fn delta(self, end: Self) -> f64 {
        self.translation
            .delta(end.translation)
            .hypot(self.rotation.delta(end.rotation))
            .hypot(self.scale.delta(end.scale))
    }
    fn advance(self, end: Self, distance: f64, delta: f64) -> Self {
        Self {
            translation: self.translation.advance(end.translation, distance, delta),
            rotation: self.rotation.advance(end.rotation, distance, delta),
            scale: self.scale.advance(end.scale, distance, delta),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Keyframe<T> {
    pub time: Duration,
    pub value: T,
    pub ease: Ease,
}

impl<T> Keyframe<T> {
    pub fn new(time: Duration, value: T) -> Self {
        Self {
            time,
            value,
            ease: Ease::Linear,
        }
    }

    #[must_use]
    pub fn with_ease(mut self, ease: Ease) -> Self {
        self.ease = ease;
        self
    }
}

#[derive(Debug, Clone, Copy)]
struct Span {
    curve: Curve,
    delta: f64,
}

/// A compiled property curve. Keys may arrive in any order. The last edit
/// at each timestamp wins. Sampling allocates nothing and needs no cursor.
#[derive(Debug, Clone)]
pub struct Channel<T> {
    keys: Vec<Keyframe<T>>,
    spans: Vec<Span>,
}

impl<T: Interpolate> Channel<T> {
    pub fn new(keys: impl IntoIterator<Item = Keyframe<T>>) -> Result<Self, AnimationError> {
        let keys = chronological(keys, |key| key.time)?;
        for key in &keys {
            if !key.value.is_valid() || !key.ease.is_valid() {
                return Err(AnimationError::InvalidKey(key.time));
            }
        }
        let deltas: Vec<_> = keys
            .windows(2)
            .map(|pair| pair[0].value.delta(pair[1].value))
            .collect();
        let spans = deltas
            .iter()
            .enumerate()
            .map(|(index, &delta)| Span {
                delta,
                curve: Curve::compile(&keys, &deltas, index),
            })
            .collect();
        Ok(Self { keys, spans })
    }

    pub fn keys(&self) -> &[Keyframe<T>] {
        &self.keys
    }

    /// Clamp to the first/last value outside the authored range.
    pub fn sample(&self, time: Duration) -> T {
        self.evaluate(time).0
    }

    /// Cycle or bounce after the last key. The authored end time itself
    /// always samples the final value, including for a single-key channel.
    pub fn sample_looped(&self, time: Duration, mode: LoopMode) -> T {
        let first = self.keys[0].time;
        let last = self.keys[self.keys.len() - 1].time;
        if time <= last || first == last {
            return self.sample(time);
        }
        let period = (last - first).as_nanos();
        let elapsed = (time - first).as_nanos();
        let remainder = elapsed % period;
        let dt = Duration::new(
            (remainder / 1_000_000_000) as u64,
            (remainder % 1_000_000_000) as u32,
        );
        if mode == LoopMode::PingPong && elapsed / period % 2 == 1 {
            self.sample(last - dt)
        } else {
            self.sample(first + dt)
        }
    }

    fn evaluate(&self, time: Duration) -> (T, f64) {
        let next = self.keys.partition_point(|key| key.time <= time);
        if next == 0 {
            return (self.keys[0].value, 0.0);
        }
        let start = &self.keys[next - 1];
        let Some(end) = self.keys.get(next) else {
            return (start.value, 0.0);
        };
        let Span { curve, delta } = self.spans[next - 1];
        let (distance, speed) = curve.sample(
            (time - start.time).as_nanos(),
            (end.time - time).as_nanos(),
            delta,
        );
        let value = if distance == 0.0 {
            start.value
        } else {
            start.value.advance(end.value, distance, delta)
        };
        (value, speed)
    }
}

// Stable sorting preserves edit order at equal times. Reverse first so
// deduplication keeps the most recently authored value and its handles.
fn chronological<K>(
    keys: impl IntoIterator<Item = K>,
    time: impl Fn(&K) -> Duration,
) -> Result<Vec<K>, AnimationError> {
    let mut keys: Vec<_> = keys.into_iter().collect();
    if keys.is_empty() {
        return Err(AnimationError::EmptyChannel);
    }
    keys.reverse();
    keys.sort_by_key(&time);
    keys.dedup_by_key(|key| time(key));
    Ok(keys)
}

impl Channel<f32> {
    /// Signed units per second, using the outgoing derivative on exact keys.
    pub fn velocity(&self, time: Duration) -> f32 {
        finite_f32(self.evaluate(time).1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopMode {
    Cycle,
    PingPong,
}

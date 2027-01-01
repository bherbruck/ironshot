use std::time::Duration;

use super::AnimationError;

const NS: u128 = 1_000_000_000;

/// A rational frame rate. Times are computed independently, flooring once to
/// whole nanoseconds, so seeking and sequential rendering agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameRate {
    numerator: u32,
    denominator: u32,
}

impl FrameRate {
    /// Frames per second as a fraction, e.g. `FrameRate::new(24_000, 1001)`.
    pub fn new(numerator: u32, denominator: u32) -> Result<Self, AnimationError> {
        if denominator == 0
            || numerator < denominator
            || numerator > denominator.saturating_mul(240)
        {
            return Err(AnimationError::InvalidRate);
        }
        let (mut a, mut b) = (numerator, denominator);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Ok(Self {
            numerator: numerator / a,
            denominator: denominator / a,
        })
    }

    pub fn numerator(self) -> u32 {
        self.numerator
    }

    pub fn denominator(self) -> u32 {
        self.denominator
    }

    /// Frame frequency for interpolation. Use integer timestamps for seeking.
    pub fn as_f64(self) -> f64 {
        f64::from(self.numerator) / f64::from(self.denominator)
    }

    /// First sample at or after this frame boundary, including at fractional rates.
    pub fn first_sample(self, frame: u64, sample_rate: u32) -> u64 {
        let scaled = u128::from(frame) * u128::from(sample_rate) * u128::from(self.denominator);
        scaled
            .div_ceil(u128::from(self.numerator))
            .try_into()
            .unwrap_or(u64::MAX)
    }

    fn period_numerator(self) -> u128 {
        NS * u128::from(self.denominator)
    }

    pub fn time(self, frame: u64) -> Duration {
        // Even the maximum u64 frame, u32 denominator and nanosecond
        // multiplier fit in u128. At >= 1 fps the seconds always fit u64.
        let ns = u128::from(frame) * self.period_numerator() / u128::from(self.numerator);
        Duration::new((ns / NS) as u64, (ns % NS) as u32)
    }

    /// Absolute frame position of a [`Shutter::samples`] timestamp for `frame`.
    ///
    /// Only the signed offset from the center uses the rounded frame period.
    /// Converting the full timestamp back to frames could sample a hold curve
    /// just before its key, even at the center of the exposure.
    pub fn sample_frame(self, frame: u64, time: Duration) -> f64 {
        let center = self.time(frame);
        let offset = time.abs_diff(center).div_duration_f64(self.time(1));
        frame as f64 + if time < center { -offset } else { offset }
    }

    /// Index of the frame containing `time`, saturating at the last u64 index.
    pub fn frame_at(self, time: Duration) -> u64 {
        // Invert floor(k * period) <= t by solving k * period < t + 1.
        let n = ((time.as_nanos() + 1) * u128::from(self.numerator) - 1) / self.period_numerator();
        n.try_into().unwrap_or(u64::MAX)
    }

    /// Number of frames whose starting timestamps fall in [0, duration).
    pub fn frames_for(self, duration: Duration) -> u64 {
        (duration.as_nanos() * u128::from(self.numerator))
            .div_ceil(self.period_numerator())
            .try_into()
            .unwrap_or(u64::MAX)
    }
}

impl std::fmt::Display for FrameRate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.denominator == 1 {
            write!(f, "{}", self.numerator)
        } else {
            write!(f, "{}/{}", self.numerator, self.denominator)
        }
    }
}

/// Linear exposure weights used for sub-frame motion blur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutterKernel {
    Box,
    Trapezoid,
    Hann,
}

#[derive(Debug, Clone, Copy)]
pub struct Shutter {
    count: u8,
    degrees: u16,
    weights: [f32; 16],
}

impl Shutter {
    /// Precompute the symmetric, normalized kernel once for the shot.
    pub fn new(count: u8, degrees: u16, kernel: ShutterKernel) -> Result<Self, AnimationError> {
        if !(1..=16).contains(&count) || degrees > 360 {
            return Err(AnimationError::InvalidShutter);
        }
        let n = f64::from(count);
        let mut weights = [0.0; 16];
        let mut sum = 0.0;
        for i in 0..count {
            let u = (f64::from(i.min(count - 1 - i)) + 0.5) / n;
            let weight = match kernel {
                ShutterKernel::Box => 1.0,
                ShutterKernel::Trapezoid => (u / n.recip().max(0.2)).min(1.0),
                ShutterKernel::Hann => (std::f64::consts::PI * u).sin().powi(2),
            };
            weights[usize::from(i)] = weight;
            sum += weight;
        }
        Ok(Self {
            count,
            degrees,
            weights: weights.map(|w| (w / sum) as f32),
        })
    }

    /// Midpoint taps centered on the frame timestamp. Clamp pre-roll to zero.
    /// Accumulate the returned weights in linear light before tone mapping.
    pub fn samples(
        &self,
        rate: FrameRate,
        frame: u64,
    ) -> impl ExactSizeIterator<Item = (Duration, f32)> + '_ {
        let center = rate.time(frame);
        let exposure = rate.time(1).as_nanos() as u64 * u64::from(self.degrees) / 360;
        let n = u64::from(self.count);
        (0..self.count).map(move |i| {
            let k = 2 * u64::from(i) + 1;
            let dt = Duration::from_nanos((exposure * k.abs_diff(n) + n) / (2 * n));
            let time = if k < n {
                center.saturating_sub(dt)
            } else {
                center.saturating_add(dt)
            };
            (time, self.weights[usize::from(i)])
        })
    }
}

/// Linear progress over an interval. A zero-length interval is a step.
pub fn ramp(time: Duration, start: Duration, duration: Duration) -> f32 {
    if time < start {
        0.0
    } else if duration.is_zero() || time - start >= duration {
        1.0
    } else {
        (time - start).div_duration_f32(duration)
    }
}

/// Quintic smootherstep with zero velocity and acceleration at either rest.
pub fn smoother(progress: f32) -> f32 {
    let t = f64::from(progress.clamp(0.0, 1.0));
    (t * t * t * (t * (6.0 * t - 15.0) + 10.0)) as f32
}

pub fn ease_window(time: Duration, start: Duration, duration: Duration) -> f32 {
    smoother(ramp(time, start, duration))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_frame_boundaries() {
        let rate = FrameRate::new(60, 1).unwrap();
        assert_eq!(rate, FrameRate::new(120, 2).unwrap());
        assert_eq!(rate.time(2_160_000), Duration::from_secs(36000));
        assert_eq!(rate.frames_for(Duration::from_millis(4500)), 270);
        assert_eq!(rate.frame_at(Duration::from_nanos(566_666_666)), 34);
        for (n, d) in [
            (1, 1),
            (24_000, 1001),
            (60_000, 1001),
            (240, 1),
            (u32::MAX, u32::MAX - 1),
        ] {
            let rate = FrameRate::new(n, d).unwrap();
            for f in [1, 17, 123, 479, 2_160_001, u64::MAX] {
                assert_eq!(rate.frame_at(rate.time(f)), f);
                assert_eq!(rate.frame_at(rate.time(f) - Duration::from_nanos(1)), f - 1);
                assert_eq!(rate.frames_for(rate.time(f)), f);
            }
        }
        for (n, d) in [(0, 0), (1, 0), (0, 1), (1, 2), (241, 1)] {
            assert!(FrameRate::new(n, d).is_err());
        }
    }

    #[test]
    fn sample_boundaries_do_not_accumulate_rounding() {
        let rate = FrameRate::new(30_000, 1001).unwrap();
        assert_eq!(rate.to_string(), "30000/1001");
        assert_eq!(rate.first_sample(1, 48_000), 1602);
        assert_eq!(rate.first_sample(2, 48_000), 3204);
        assert_eq!(rate.first_sample(3, 48_000), 4805);
        assert_eq!(rate.first_sample(30_000, 48_000), 48_048_000);
        assert_eq!(rate.first_sample(u64::MAX, u32::MAX), u64::MAX);
    }

    #[test]
    fn symmetric_shutter() {
        let rate = FrameRate::new(60, 1).unwrap();
        for kernel in [
            ShutterKernel::Box,
            ShutterKernel::Trapezoid,
            ShutterKernel::Hann,
        ] {
            for n in 1..=16 {
                let shutter = Shutter::new(n, 180, kernel).unwrap();
                let taps: Vec<_> = shutter.samples(rate, 10).collect();
                let sum: f32 = taps.iter().map(|(_, w)| w).sum();
                assert!((sum - 1.0).abs() < 2e-7);
                for ((t, w), (s, v)) in taps.iter().zip(taps.iter().rev()) {
                    assert_eq!(*t + *s, rate.time(10) * 2);
                    assert_eq!(w, v);
                }
            }
        }
        let shutter = Shutter::new(4, 180, ShutterKernel::Hann).unwrap();
        let (first, w) = shutter.samples(rate, 0).next().unwrap();
        assert_eq!(first, Duration::ZERO);
        assert!((w - 0.0732233).abs() < 0.0001);
        assert!(Shutter::new(0, 180, ShutterKernel::Box).is_err());
        assert!(Shutter::new(16, 361, ShutterKernel::Box).is_err());
    }

    #[test]
    fn shutter_positions_keep_exact_center_keys_at_fractional_rates() {
        let rate = FrameRate::new(30_000, 1_001).unwrap();
        for frame in [0, 1, 37, 2_160_001, u64::from(u32::MAX)] {
            for (count, degrees) in [(1, 360), (5, 180), (16, 0)] {
                let shutter = Shutter::new(count, degrees, ShutterKernel::Box).unwrap();
                let positions: Vec<_> = shutter
                    .samples(rate, frame)
                    .map(|(time, _)| rate.sample_frame(frame, time))
                    .collect();
                assert_eq!(positions.len(), usize::from(count));
                assert_eq!(positions[positions.len() / 2], frame as f64);
                if degrees == 0 {
                    assert!(positions.iter().all(|&p| p == frame as f64));
                }
            }
        }
    }

    #[test]
    fn shutter_positions_use_integer_nanosecond_offsets_and_clamp_preroll() {
        let rate = FrameRate::new(30_000, 1_001).unwrap();
        let shutter = Shutter::new(4, 360, ShutterKernel::Box).unwrap();
        // The period is 33,366,666 ns. The two midpoint distances round
        // in opposite directions, unlike ideal eighths of a frame.
        let near = 4_170_833. / 33_366_666.;
        let far = 12_512_500. / 33_366_666.;
        for (frame, expected) in [
            (0, [0., 0., near, far]),
            (1, [1. - far, 1. - near, 1. + near, 1. + far]),
        ] {
            for ((time, _), position) in shutter.samples(rate, frame).zip(expected) {
                assert!((rate.sample_frame(frame, time) - position).abs() < 1e-15);
            }
        }
    }

    #[test]
    fn window_clamps() {
        let t = Duration::from_secs(1);
        assert_eq!(ramp(Duration::ZERO, t, Duration::ZERO), 0.0);
        assert_eq!(ramp(t, t, Duration::ZERO), 1.0);
        assert_eq!(ease_window(t * 2, t, t * 2), 0.5);
        assert_eq!(ease_window(t * 4, t, t * 2), 1.0);
    }
}

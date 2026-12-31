//! 3D extension of Bloodshot's arc-length PointTrack.
use super::{AnimationError, Curve, Keyframe, chronological};
use glam::{DVec3, Vec3};
use std::time::Duration;

#[derive(Debug, Clone, Copy, Default)]
pub enum Tangents {
    Linear,
    /// Keep the tangent parallel to the chord through the neighboring keys.
    #[default]
    AutoBezier,
    /// Control point offsets relative to this key, in scene units.
    Bezier {
        incoming: Vec3,
        outgoing: Vec3,
    },
}

impl Tangents {
    fn offsets(self, keys: &[Keyframe<Vec3>], i: usize) -> Result<(DVec3, DVec3), AnimationError> {
        let key = keys[i];
        match self {
            Self::Linear => Ok((DVec3::ZERO, DVec3::ZERO)),
            Self::AutoBezier => {
                let a = keys[i.saturating_sub(1)].value.as_dvec3();
                let b = keys[(i + 1).min(keys.len() - 1)].value.as_dvec3();
                let p = key.value.as_dvec3();
                let direction = (b - a).normalize_or_zero() / 3.0;
                Ok((-direction * p.distance(a), direction * p.distance(b)))
            }
            Self::Bezier { incoming, outgoing } => {
                if !incoming.is_finite() || !outgoing.is_finite() {
                    return Err(AnimationError::InvalidKey(key.time));
                }
                Ok((incoming.as_dvec3(), outgoing.as_dvec3()))
            }
        }
    }
}

/// A 3D trajectory with independent geometric and temporal control.
/// Linear temporal interpolation means constant travel speed on each curve.
#[derive(Clone, Debug)]
pub struct MotionPath {
    keys: Vec<Keyframe<Vec3>>,
    spans: Vec<(Curve, Segment)>,
}

impl MotionPath {
    /// Automatically align tangents through the neighboring positions.
    pub fn new(keys: impl IntoIterator<Item = Keyframe<Vec3>>) -> Result<Self, AnimationError> {
        Self::with_tangents(keys.into_iter().map(|k| (k, Tangents::AutoBezier)))
    }

    pub fn with_tangents(
        keys: impl IntoIterator<Item = (Keyframe<Vec3>, Tangents)>,
    ) -> Result<Self, AnimationError> {
        let entries = chronological(keys, |(key, _)| key.time)?;
        let (keys, handles): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
        let mut segments = Vec::with_capacity(keys.len() - 1);
        let mut outgoing = DVec3::ZERO;
        for (i, key) in keys.iter().enumerate() {
            if !key.value.is_finite() || !key.ease.is_valid() {
                return Err(AnimationError::InvalidKey(key.time));
            }
            let (incoming, next) = handles[i].offsets(&keys, i)?;
            if i > 0 {
                let delta = key.value.as_dvec3() - keys[i - 1].value.as_dvec3();
                segments.push(Segment::new(delta, outgoing, incoming));
            }
            outgoing = next;
        }
        let lengths: Vec<_> = segments.iter().map(|s| s.length).collect();
        let spans = segments
            .into_iter()
            .enumerate()
            .map(|(i, s)| (Curve::compile(&keys, &lengths, i), s))
            .collect();
        Ok(Self { keys, spans })
    }

    pub fn sample(&self, time: Duration) -> Vec3 {
        self.sample_with_velocity(time).0
    }

    /// Return position and analytic velocity in scene units per second.
    /// At a key use the outgoing tangent, at or after the final key rest.
    pub fn sample_with_velocity(&self, time: Duration) -> (Vec3, Vec3) {
        let next = self.keys.partition_point(|k| k.time <= time);
        if next == 0 {
            return (self.keys[0].value, Vec3::ZERO);
        }
        let start = self.keys[next - 1];
        let Some(end) = self.keys.get(next) else {
            return (start.value, Vec3::ZERO);
        };
        let (curve, segment) = &self.spans[next - 1];
        let (distance, speed) = curve.sample(
            (time - start.time).as_nanos(),
            (end.time - time).as_nanos(),
            segment.length,
        );
        let t = segment.parameter(distance);
        let offset = t * (segment.c + t * (segment.b + t * segment.a));
        let position = start.value.as_dvec3() + offset;
        let velocity = segment.direction(t) * speed;
        let narrow = |v: DVec3| {
            v.clamp(DVec3::splat(f32::MIN as f64), DVec3::splat(f32::MAX as f64))
                .as_vec3()
        };
        (narrow(position), narrow(velocity))
    }
}

#[derive(Clone, Debug)]
struct Segment {
    a: DVec3,
    b: DVec3,
    c: DVec3,
    length: f64,
    // Cubic parameter and cumulative distance at each panel boundary.
    table: Vec<(f64, f64)>,
}

impl Segment {
    fn new(delta: DVec3, outgoing: DVec3, incoming: DVec3) -> Self {
        if outgoing == DVec3::ZERO && incoming == DVec3::ZERO {
            return Self {
                a: DVec3::ZERO,
                b: DVec3::ZERO,
                c: delta,
                length: delta.length(),
                table: Vec::new(),
            };
        }
        let mut s = Self {
            a: 3.0 * (outgoing - incoming) - 2.0 * delta,
            b: 3.0 * (delta + incoming - 2.0 * outgoing),
            c: 3.0 * outgoing,
            length: 0.0,
            table: vec![(0., 0.)],
        };
        let tolerance = s.integral(0., 1.) * 1e-11;
        let (mut t, mut step) = (0.0_f64, 0.125_f64);
        while t < 1.0 {
            let end = (t + step).min(1.0);
            let mid = (t + end) * 0.5;
            let length = s.integral(t, mid) + s.integral(mid, end);
            if step > 1e-6
                && (s.tangent(t).dot(s.tangent(end)) < 0.
                    || (length - s.integral(t, end)).abs() > tolerance)
            {
                step *= 0.5;
                continue;
            }
            t = end;
            s.length += length;
            s.table.push((t, s.length));
            step = (2. * step).min(0.125);
        }
        s
    }

    fn tangent(&self, t: f64) -> DVec3 {
        self.c + t * (2. * self.b + t * 3. * self.a)
    }

    // At a cusp or collapsed handle use the first nonzero term in the
    // derivative's local expansion. At t=1 approach from the left.
    fn direction(&self, t: f64) -> DVec3 {
        self.tangent(t)
            .try_normalize()
            .or_else(|| {
                let sign = if t == 1.0 { -1.0 } else { 1.0 };
                (sign * (self.b + 3.0 * t * self.a)).try_normalize()
            })
            .unwrap_or_else(|| self.a.normalize_or_zero())
    }

    // Five-point Gauss–Legendre quadrature of |B'(t)| over a panel.
    fn integral(&self, start: f64, end: f64) -> f64 {
        let h = (end - start) * 0.5;
        let mid = start + h;
        let pair = |x: f64| self.tangent(mid - h * x).length() + self.tangent(mid + h * x).length();
        h * (0.5688888888888889 * self.tangent(mid).length()
            + 0.4786286704993665 * pair(0.5384693101056831)
            + 0.2369268850561891 * pair(0.906179845938664))
    }

    // Locate the containing panel, then solve its partial length. Bisect
    // near stationary tangents where Newton might leave the bracket.
    fn parameter(&self, distance: f64) -> f64 {
        if distance <= 0.0 {
            return 0.;
        }
        if distance >= self.length {
            return 1.;
        }
        if self.table.is_empty() {
            return distance / self.length;
        }
        let i = self.table.partition_point(|&(_, d)| d <= distance);
        let (start, base) = self.table[i - 1];
        let (end, limit) = self.table[i];
        let (mut lo, mut hi) = (start, end);
        let mut t = start + (end - start) * (distance - base) / (limit - base);
        for _ in 0..32 {
            let miss = self.integral(start, t) - (distance - base);
            if miss.abs() < self.length * 1e-12 {
                break;
            }
            if miss < 0.0 {
                lo = t;
            } else {
                hi = t;
            }
            let candidate = t - miss / self.tangent(t).length();
            t = if lo < candidate && candidate < hi {
                candidate
            } else {
                0.5 * (lo + hi)
            };
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_follows_distance_instead_of_parameter() {
        let path = MotionPath::with_tangents([
            (
                Keyframe::new(Duration::ZERO, Vec3::ZERO),
                Tangents::Bezier {
                    incoming: Vec3::ZERO,
                    outgoing: Vec3::X,
                },
            ),
            (
                Keyframe::new(Duration::from_secs(1), Vec3::X),
                Tangents::Linear,
            ),
        ])
        .unwrap();
        for ms in [0, 125, 250, 500, 750, 875, 1000] {
            assert!(
                path.sample(Duration::from_millis(ms))
                    .abs_diff_eq(Vec3::X * (ms as f32 / 1000.), 1e-6)
            );
        }
    }

    #[test]
    fn curved_path_has_constant_speed_and_a_continuous_tangent() {
        let path = MotionPath::new([
            Keyframe::new(Duration::ZERO, Vec3::ZERO),
            Keyframe::new(Duration::from_secs(1), Vec3::X),
            Keyframe::new(Duration::from_secs(2), Vec3::X + Vec3::Y),
        ])
        .unwrap();
        let (_, velocity) = path.sample_with_velocity(Duration::from_secs(1));
        assert!(
            velocity
                .normalize()
                .abs_diff_eq((Vec3::X + Vec3::Y).normalize(), 1e-6)
        );
        for ms in (0..2000).step_by(25) {
            let (_, v) = path.sample_with_velocity(Duration::from_millis(ms));
            assert!((v.length() - velocity.length()).abs() < 1e-6);
        }
        assert_eq!(
            path.sample_with_velocity(Duration::from_secs(2)).1,
            Vec3::ZERO
        );
    }

    #[test]
    fn manual_handles_allow_a_return_to_the_same_point() {
        let path = MotionPath::with_tangents([
            (
                Keyframe::new(Duration::ZERO, Vec3::ZERO),
                Tangents::Bezier {
                    incoming: Vec3::ZERO,
                    outgoing: Vec3::Z,
                },
            ),
            (
                Keyframe::new(Duration::from_secs(1), Vec3::ZERO),
                Tangents::Bezier {
                    incoming: Vec3::Z,
                    outgoing: Vec3::ZERO,
                },
            ),
        ])
        .unwrap();
        assert!(
            path.sample(Duration::from_millis(500))
                .abs_diff_eq(Vec3::Z * 0.75, 1e-6)
        );
    }
}

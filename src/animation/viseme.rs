//! Time-based lip sync for stop-motion faces, morphs and joint rigs.
//!
//! Estimate timing from a recording with [crate::animation::speech::align].
//! Use [VisemeTrack::from_words] for timed English dialogue or
//! [VisemeTrack::new] for phoneme alignments mapped to [Viseme]. For a
//! replacement mouth, sample [FaceCue::dominant]. For continuous deformation,
//! use the normalized [FaceCue::weights] or [FaceCue::apply] on a clip pose.
//! The track is stateless, so sub-frame motion blur and seeking agree.

use super::rig::{Pose, RigError};
use glam::{Quat, Vec3};
use std::time::Duration;

mod english;
pub use english::word_visemes;

#[cfg(test)]
mod tests;

/// Bloodshot's twelve mouth shapes in morph-weight order.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Viseme {
    #[default]
    Rest,
    Mm,
    Fv,
    Th,
    Dd,
    Ch,
    Ee,
    Eh,
    Ah,
    Oh,
    Ooh,
    Aside,
}

impl Viseme {
    pub const ALL: [Self; 12] = [
        Self::Rest,
        Self::Mm,
        Self::Fv,
        Self::Th,
        Self::Dd,
        Self::Ch,
        Self::Ee,
        Self::Eh,
        Self::Ah,
        Self::Oh,
        Self::Ooh,
        Self::Aside,
    ];

    fn weight(self) -> u128 {
        match self {
            Self::Ee | Self::Eh | Self::Ah | Self::Oh | Self::Ooh => 2,
            _ => 1,
        }
    }
}

/// An aligned word before visual anticipation is applied.
#[derive(Debug, Clone, Copy)]
pub struct TimedWord<'a> {
    pub text: &'a str,
    pub start: Duration,
    pub end: Duration,
}

/// A nonempty interval on the dialogue timeline.
#[derive(Debug, Clone, Copy)]
pub struct TimedViseme {
    pub viseme: Viseme,
    pub start: Duration,
    pub end: Duration,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Shift mouth motion ahead of the corresponding speech.
    pub lead: Duration,
    /// Pre-roll before the dialogue begins.
    pub lead_in: Duration,
    /// Maximum duration of one transition. Zero gives hard cuts.
    pub blend: Duration,
    /// Settle to rest across gaps at least this long.
    pub pause: Duration,
    /// Approximate blink spacing. Zero disables automatic blinks.
    pub blink_interval: Duration,
    /// Repeatable blink timing variation.
    pub seed: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            lead: Duration::from_millis(50),
            lead_in: Duration::ZERO,
            blend: Duration::from_millis(65),
            pause: Duration::from_millis(180),
            blink_interval: Duration::from_millis(3200),
            seed: 1,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum VisemeError {
    #[error("dialogue intervals must have positive duration and cannot overlap at {0:?}")]
    Timing(Duration),
    #[error("a face binding references missing joint {0}")]
    Joint(usize),
    #[error(transparent)]
    Rig(#[from] RigError),
}

/// Add one facial control to an existing parent-relative joint transform.
/// Translation is in parent coordinates. Rotation is a local scaled axis
/// (axis times radians). Scale is additive, so zero leaves the scale alone.
#[derive(Clone, Copy, Debug, Default)]
pub struct FaceBinding {
    pub joint: usize,
    pub control: Control,
    pub translation: Vec3,
    pub rotation: Vec3,
    pub scale: Vec3,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum Control {
    Mouth(Viseme),
    #[default]
    Blink,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceCue {
    /// Weights sum to one, including the rest shape. See [Viseme::ALL].
    pub weights: [f32; 12],
    /// Zero means open, one means closed.
    pub blink: f32,
}

impl FaceCue {
    pub fn weight(self, viseme: Viseme) -> f32 {
        self.weights[viseme as usize]
    }

    pub fn dominant(self) -> Viseme {
        Viseme::ALL
            .into_iter()
            .max_by(|&a, &b| self.weight(a).total_cmp(&self.weight(b)))
            .unwrap()
    }

    /// Layer facial movement over the supplied base pose, preserving the
    /// skeleton for subsequent skinning or IK. Bindings compose in order.
    pub fn apply(self, pose: &Pose, bindings: &[FaceBinding]) -> Result<Pose, VisemeError> {
        let mut locals = pose.local_transforms().to_vec();
        for binding in bindings {
            let weight = match binding.control {
                Control::Mouth(v) => self.weight(v),
                Control::Blink => self.blink,
            };
            let joint = locals
                .get_mut(binding.joint)
                .ok_or(VisemeError::Joint(binding.joint))?;
            joint.translation += binding.translation * weight;
            joint.scale += binding.scale * weight;
            joint.rotation *= Quat::from_scaled_axis(binding.rotation * weight);
        }
        Ok(pose.skeleton().pose(&locals)?)
    }
}

/// A sorted timeline with at most two simultaneous mouth shapes.
#[derive(Clone, Debug)]
pub struct VisemeTrack {
    cues: Vec<TimedViseme>,
    options: Options,
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl VisemeTrack {
    /// Build a track from explicit intervals. Use [Viseme::Aside] for a
    /// timed smirk or [Viseme::Rest] for an explicit neutral pose.
    pub fn new(
        cues: impl IntoIterator<Item = TimedViseme>,
        options: Options,
    ) -> Result<Self, VisemeError> {
        let mut cues: Vec<_> = cues.into_iter().collect();
        cues.sort_by_key(|c| c.start);
        let mut last = Duration::ZERO;
        for cue in &cues {
            if cue.start < last || cue.start >= cue.end {
                return Err(VisemeError::Timing(cue.start));
            }
            last = cue.end;
        }
        Ok(Self { cues, options })
    }

    /// Allocate twice as much time to vowels. A short word with a lip
    /// closure keeps that closure even at stop-motion frame rates.
    pub fn from_words<'a>(
        words: impl IntoIterator<Item = TimedWord<'a>>,
        options: Options,
    ) -> Result<Self, VisemeError> {
        let mut cues = Vec::new();
        for word in words {
            if word.start >= word.end {
                return Err(VisemeError::Timing(word.start));
            }
            let duration = word.end - word.start;
            let mut shapes = word_visemes(word.text);
            if duration <= Duration::from_millis(85) && shapes.contains(&Viseme::Mm) {
                shapes = vec![Viseme::Mm];
            }
            let total: u128 = shapes.iter().map(|v| v.weight()).sum();
            let mut start = word.start;
            let mut elapsed = 0;
            for viseme in shapes {
                elapsed += viseme.weight();
                let ns = duration
                    .as_nanos()
                    .checked_mul(elapsed)
                    .ok_or(VisemeError::Timing(start))?
                    / total;
                let end = word.start
                    + Duration::new((ns / 1_000_000_000) as u64, (ns % 1_000_000_000) as u32);
                cues.push(TimedViseme { start, end, viseme });
                start = end;
            }
        }
        Self::new(cues, options)
    }

    /// Authored intervals before applying lead-in and anticipation.
    pub fn cues(&self) -> &[TimedViseme] {
        &self.cues
    }

    pub fn sample(&self, time: Duration) -> FaceCue {
        let t = time.saturating_add(self.options.lead);
        let (a, b, f) = if t < self.options.lead_in {
            (Viseme::Rest, Viseme::Rest, 0.)
        } else {
            self.mouth(t - self.options.lead_in)
        };
        let mut weights = [0.; 12];
        weights[a as usize] = 1. - f;
        weights[b as usize] += f;
        FaceCue {
            weights,
            blink: self.blink(time),
        }
    }

    fn mouth(&self, t: Duration) -> (Viseme, Viseme, f32) {
        let i = self.cues.partition_point(|c| c.start <= t);
        let Some(previous) = i.checked_sub(1).map(|index| self.cues[index]) else {
            return (Viseme::Rest, Viseme::Rest, 0.);
        };
        let next = self.cues.get(i);
        let join = next.is_some_and(|n| n.start - previous.end < self.options.pause);
        if t >= previous.end && !join {
            let blend = self.options.blend.min(self.options.pause / 2);
            return (
                previous.viseme,
                Viseme::Rest,
                fraction(t - previous.end, blend),
            );
        }
        let from = if i >= 2 && previous.start - self.cues[i - 2].end < self.options.pause {
            self.cues[i - 2].viseme
        } else {
            Viseme::Rest
        };
        let duration = previous.end - previous.start;
        // A bilabial needs a quick, complete seal. A slow attack would
        // leave the mouth open at the audible consonant.
        let attack = if previous.viseme == Viseme::Mm {
            (duration / 4).min(Duration::from_millis(30))
        } else {
            duration / 2
        };
        (
            from,
            previous.viseme,
            fraction(t - previous.start, self.options.blend.min(attack)),
        )
    }

    // Derive each blink from its time slot. Avoid a global RNG and lists
    // proportional to clip duration. The eye closes faster than it reopens.
    fn blink(&self, time: Duration) -> f32 {
        let interval = self.options.blink_interval;
        if interval.is_zero() {
            return 0.;
        }
        let width = interval.as_nanos().max(250_000_000);
        let slot = (time.as_nanos() + width / 2) / width;
        if slot == 0 {
            return 0.;
        }
        let mut x = (slot as u64)
            .wrapping_add(self.options.seed)
            .wrapping_mul(0x9e3779b97f4a7c15);
        x ^= x >> 29;
        let jitter = (x as f64 / u64::MAX as f64 - 0.5) * 0.24;
        let offset = time.as_nanos() as i128 - (slot * width) as i128;
        let seconds = (offset as f64 - jitter * width as f64) as f32 * 1e-9;
        smooth((seconds + 0.066) / 0.052) * smooth((0.094 - seconds) / 0.080)
    }
}

fn fraction(elapsed: Duration, span: Duration) -> f32 {
    if elapsed >= span {
        1.
    } else {
        smooth(elapsed.as_secs_f32() / span.as_secs_f32())
    }
}

//! V1 automation uses absolute, nearest-even sample boundaries. A seek can
//! start anywhere in an envelope without advancing a cursor or a filter.
use super::{Curve, FrameRate, RATE, Result, Strip, ensure};
use crate::plate::transform::Ease;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
#[serde(transparent)]
pub(super) struct Level(Curve);

impl Default for Level {
    fn default() -> Self {
        Self(super::unity())
    }
}

impl Level {
    pub(super) fn base_gain(&self) -> Result<f32> {
        self.0.validate(-120. ..=36.)?;
        Ok(match self.0 {
            Curve::Constant(db) => linear(db),
            Curve::Keys(_) => 1.,
        })
    }
}

fn linear(db: f64) -> f32 {
    if db == 0. {
        1.
    } else {
        10_f64.powf(db / 20.) as f32
    }
}

fn sample_at(frame: i64, fps: FrameRate) -> i128 {
    let n = i128::from(frame) * i128::from(RATE) * i128::from(fps.denominator());
    let d = i128::from(fps.numerator());
    let floor = n.div_euclid(d);
    let rem = n.rem_euclid(d) * 2;
    floor + i128::from(rem > d || (rem == d && floor % 2 != 0))
}

struct Point {
    at: i128,
    value: f64,
    ease: Ease,
    controls: Option<[f64; 4]>,
}

impl Point {
    fn interpolate(&self, right: &Self, at: i128) -> f64 {
        if self.at == at || self.ease == Ease::Hold || self.value == right.value {
            return self.value;
        }
        let u = (at - self.at) as f64 / (right.at - self.at) as f64;
        let t = match self.ease {
            Ease::Linear => u,
            Ease::Hold => 0.,
            Ease::Smooth => u * u * (3. - 2. * u),
            Ease::Bezier => bezier(u, self.controls.expect("validated Bezier handles")),
        };
        self.value + (right.value - self.value) * t
    }
}

// Time is the horizontal coordinate of a monotone cubic. Bisection also
// handles the stationary tangent at x1=1, x2=0.
fn bezier(x: f64, [x1, y1, x2, y2]: [f64; 4]) -> f64 {
    let cubic = |a: f64, b: f64, t: f64| {
        let s = 1. - t;
        t * (3. * s * (s * a + t * b) + t * t)
    };
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..52 {
        let t = (lo + hi) * 0.5;
        let now = cubic(x1, x2, t);
        if now == x {
            return cubic(y1, y2, t);
        }
        if now < x {
            lo = t;
        } else {
            hi = t;
        }
    }
    cubic(y1, y2, (lo + hi) * 0.5)
}

pub(super) struct Envelope {
    points: Vec<Point>,
    fade_in: Option<(i128, i128)>,
    fade_out: Option<(i128, i128)>,
}

impl Envelope {
    pub(super) fn new(strip: &Strip, fps: FrameRate) -> Result<Self> {
        let duration = strip.end.checked_sub(strip.start);
        ensure!(
            duration.is_some_and(|n| n > 0),
            "invalid audio strip interval"
        );
        let points = match &strip.gain_db.0 {
            Curve::Constant(_) => Vec::new(),
            Curve::Keys(keys) => {
                strip.gain_db.0.validate(-120. ..=36.)?;
                keys.iter()
                    .map(|k| Point {
                        at: sample_at(i64::from(strip.start) + k.0.at, fps),
                        value: k.0.value,
                        ease: k.0.ease,
                        controls: k.0.bezier.map(|p| p.map(|v| f64::from(v as f32))),
                    })
                    .collect()
            }
        };
        let mut envelope = Self {
            points,
            fade_in: None,
            fade_out: None,
        };
        if strip.equal_power_fades {
            ensure!(
                strip.fade_in <= strip.end - strip.start
                    && strip.fade_out <= strip.end - strip.start - strip.fade_in,
                "audio fades exceed strip duration"
            );
            // Both endpoints participate. The first and last output samples
            // of an active fade reach exactly zero or unity.
            let span = |a: u32, b: u32| (sample_at(a.into(), fps), sample_at(b.into(), fps) - 1);
            envelope.fade_in =
                (strip.fade_in > 0).then(|| span(strip.start, strip.start + strip.fade_in));
            envelope.fade_out =
                (strip.fade_out > 0).then(|| span(strip.end - strip.fade_out, strip.end));
        }
        Ok(envelope)
    }

    pub(super) fn sample(&self, index: u64) -> f32 {
        let at = i128::from(index);
        let mut gain = if self.points.is_empty() {
            1.
        } else {
            let next = self.points.partition_point(|p| p.at <= at);
            let db = if next == 0 {
                self.points[0].value
            } else if let Some(right) = self.points.get(next) {
                self.points[next - 1].interpolate(right, at)
            } else {
                self.points[next - 1].value
            };
            linear(db)
        };
        let quarter_sine = |x: i128, n: i128| {
            (std::f64::consts::FRAC_PI_2 * (x.max(0) as f64 / n as f64)).sin() as f32
        };
        if let Some((first, last)) = self.fade_in
            && at < last
        {
            gain *= quarter_sine(at - first, last - first);
        }
        if let Some((first, last)) = self.fade_out
            && at > first
        {
            gain *= quarter_sine(last - at, last - first);
        }
        gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::{Clip, Track, Voice, boundary};
    use serde_json::{Value, json};
    use std::time::Duration;

    fn strip(gain: Value) -> Strip {
        serde_json::from_value(json!({"input":"test.wav","start":1,"end":8,"gain_db":gain}))
            .unwrap()
    }

    #[test]
    fn nearest_even_sample_boundaries_work_for_fractional_and_signed_frames() {
        let fps = FrameRate::new(30000, 1001).unwrap();
        assert_eq!(sample_at(-2, fps), -3203);
        assert_eq!(sample_at(1, fps), 1602);
        let half = FrameRate::new(256, 3).unwrap();
        assert_eq!(sample_at(1, half), 562);
        assert_eq!(sample_at(3, half), 1688);
        assert_eq!(sample_at(-3, half), -1688);
        let clip = strip(json!([{"at":0,"value":-30},{"at":1,"value":0}]));
        let env = Envelope::new(&clip, fps).unwrap();
        assert_eq!(env.sample(3203), 1.);
        assert!((env.sample(2402) - linear(-30. + 30. * 800. / 1601.)).abs() < 1e-7);
    }

    #[test]
    fn gain_interpolates_decibels_per_sample_and_holds_endpoints_on_seek() {
        let clip = strip(json!([
            {"at":-1,"value":-40,"audio_range":{"quiet":-60,"loud":0}},
            {"at":1,"value":0,"ease":"hold"},
            {"at":2,"value":-20,"ease":"smooth"},
            {"at":3,"value":0,"ease":"bezier","bezier":[1,0,0,1]},
            {"at":4,"value":-40}
        ]));
        let env = Envelope::new(&clip, FrameRate::new(24, 1).unwrap()).unwrap();
        for (time, db) in [
            (2000, -20.),
            (5999, 0.),
            (6000, -20.),
            (6500, -16.875),
            (9000, -20.),
            (14000, -40.),
            (3000, -10.),
        ] {
            assert!(
                (env.sample(time) - linear(db)).abs() < 1e-7,
                "sample {time}"
            );
        }
        assert_eq!(env.sample(2000), 0.1);
    }

    #[test]
    fn quarter_sine_fades_reach_zero_at_outer_samples() {
        let mut clip = strip(json!(0));
        clip.equal_power_fades = true;
        clip.fade_in = 1;
        clip.fade_out = 1;
        let env = Envelope::new(&clip, FrameRate::new(24, 1).unwrap()).unwrap();
        assert_eq!(env.sample(2000), 0.);
        assert_eq!(env.sample(3999), 1.);
        assert_eq!(env.sample(14000), 1.);
        assert_eq!(env.sample(15999), 0.);
        let x = env.sample(3000);
        let y = env.sample(15000);
        assert!((x * x + y * y - 1.).abs() < 1e-6);
        assert!((x - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.001);
    }

    #[test]
    fn sample_offsets_allow_silent_heads_and_tails_at_fractional_rates() {
        let fps = FrameRate::new(30000, 1001).unwrap();
        let mut clip = strip(json!(0));
        clip.start = 2;
        let begin = boundary(clip.start, fps);
        let buffers = [vec![[0.25, -0.25], [0.5, -0.5]]];
        let mut track = Track::default();
        track
            .push(Clip::new(0, Duration::ZERO..Duration::from_secs(1)))
            .unwrap();
        for (shift, expected) in [
            (-1, vec![[0.; 2], [0.25, -0.25], [0.5, -0.5]]),
            (1, vec![[0.5, -0.5], [0.; 2], [0.; 2]]),
        ] {
            clip.audio_offset_samples = Some(shift);
            let voice = Voice::compile(&clip, 0, &buffers[0], fps).unwrap();
            for (i, pair) in expected.into_iter().enumerate() {
                let index = begin + i as u64;
                let sample = track.audio_samples(index, RATE).unwrap().next().unwrap();
                assert_eq!(voice.read(&buffers, index, sample), pair);
            }
        }
    }

    #[test]
    fn malformed_envelopes_and_offsets_fail_before_playback() {
        for bad in [
            json!([]),
            json!(37),
            json!([{"at":-5,"value":-121}]),
            json!([{"at":2,"value":0},{"at":2,"value":1}]),
            json!([{"at":0,"value":0,"ease":"bezier"}]),
        ] {
            assert!(strip(bad).gain_db.base_gain().is_err());
        }
        for offset in [json!(null), json!(480001), json!(-480001), json!(0.1)] {
            let value = json!({"input":"test.wav","start":0,"end":1,"audio_offset_samples":offset});
            assert!(serde_json::from_value::<Strip>(value).is_err());
        }
    }
}

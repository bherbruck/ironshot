//! Exact picture clock for a forward Bloodshot speed ramp.
use anyhow::{Context, Result, ensure};
use ironshot::animation::FrameRate;
use serde::Deserialize;
use serde_json::Value;
#[cfg(any(not(target_arch = "wasm32"), test))]
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Curve {
    #[serde(default)]
    offset: u32,
    keys: Vec<Key>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    at: u32,
    speed: String,
    #[serde(default)]
    hold: bool,
}

const OVERFLOW: &str = "ramp exceeds the native clock, simplify the fractions";
const LIMIT: i128 = i64::MAX as i128;

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

// Scale and coefficient limits match the signed 64-bit project clock.
// Intermediate products use twice that width, including for falling speeds.
fn common_scale(a: i128, b: i128) -> Result<i128> {
    ensure!(b <= LIMIT, OVERFLOW);
    let scale = (a / gcd(a, b)) * b;
    ensure!(scale <= LIMIT, OVERFLOW);
    Ok(scale)
}

#[derive(Clone, Copy, Debug)]
struct Ratio {
    num: i128,
    den: i128,
}

impl Ratio {
    fn reduced(num: i128, den: i128) -> Self {
        let g = gcd(num.abs(), den);
        Self {
            num: num / g,
            den: den / g,
        }
    }

    fn speed(text: &str) -> Result<Self> {
        let digits = |s: &str| -> Result<i128> {
            ensure!(
                (1..=9).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()),
                "expected a positive integer or fraction string"
            );
            Ok(s.parse()?)
        };
        let (n, d) = text.split_once('/').unwrap_or((text, "1"));
        let (n, d) = (digits(n)?, digits(d)?);
        ensure!(
            d > 0 && n * 16 >= d && n <= 16 * d,
            "ramp speed must be 1/16..16"
        );
        let speed = Self::reduced(n, d);
        ensure!(
            speed.den <= 1_000_000,
            "ramp speed denominator exceeds 1000000"
        );
        Ok(speed)
    }

    fn nanos(self, fps: FrameRate) -> i128 {
        self.num * 1_000_000_000 * i128::from(fps.denominator())
            / (self.den * i128::from(fps.numerator()))
    }

    fn ordinal(self) -> u64 {
        (self.num / self.den) as u64
    }

    fn seconds(self, fps: FrameRate) -> f64 {
        (self.num * i128::from(fps.denominator())) as f64
            / (self.den * i128::from(fps.numerator())) as f64
    }
}

/// For an interval of length L starting at speed u and ending at v, integrate
/// u + (v-u)x/L. Store all three coefficients with one exact denominator.
#[derive(Clone, Debug)]
struct Segment {
    at: u32,
    origin: i128,
    speed: i128,
    bend: i128,
    scale: i128,
}

impl Segment {
    fn new(at: u32, end: u32, origin: Ratio, u: Ratio, v: Ratio) -> Result<Self> {
        let len = i128::from(end - at);
        let bend = Ratio::reduced(v.num * u.den - u.num * v.den, 2 * len * u.den * v.den);
        let scale = common_scale(common_scale(origin.den, u.den)?, bend.den)?;
        let scaled = |r: Ratio| r.num * (scale / r.den);
        let seg = Self {
            at,
            origin: scaled(origin),
            speed: scaled(u),
            bend: scaled(bend),
            scale,
        };
        ensure!(
            seg.origin <= LIMIT && seg.speed <= LIMIT && scaled(v) <= LIMIT,
            OVERFLOW
        );
        // Positive speeds make the last boundary the largest numerator.
        ensure!(seg.position(end).num <= LIMIT, OVERFLOW);
        Ok(seg)
    }

    fn position(&self, at: u32) -> Ratio {
        let x = i128::from(at - self.at);
        Ratio {
            num: self.origin + x * (self.speed + x * self.bend),
            den: self.scale,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Ramp {
    fps: FrameRate,
    offset: u32,
    duration: u32,
    segments: Vec<Segment>,
    source_end: Ratio,
}

impl Ramp {
    pub(crate) fn new(mut v: Value, fps: FrameRate, first: u32, duration: u32) -> Result<Self> {
        if let Some(sound) = v.as_object_mut().and_then(|obj| obj.remove("sound")) {
            ensure!(sound == "varispeed", "expected ramp.sound to be varispeed");
        }
        let Curve { offset, keys } = serde_json::from_value(v).context("invalid ramp")?;
        ensure!((2..=256).contains(&keys.len()), "expected 2..256 ramp keys");
        ensure!(keys[0].at == 0, "ramp must start at zero");
        let end = keys.last().unwrap().at;
        ensure!(
            duration > 0 && offset.checked_add(duration).is_some_and(|n| n <= end),
            "ramp offset + duration exceeds final key or duration is empty"
        );

        let mut segments = Vec::with_capacity(keys.len() - 1);
        let mut origin = Ratio::reduced(first.into(), 1);
        let mut speed = Ratio::speed(&keys[0].speed).context("ramp.keys[0].speed")?;
        for (i, [a, b]) in keys.array_windows().enumerate() {
            ensure!(
                a.at < b.at && b.at <= i32::MAX as u32,
                "ramp key positions must strictly increase through at most 2147483647"
            );
            let next =
                Ratio::speed(&b.speed).with_context(|| format!("ramp.keys[{}].speed", i + 1))?;
            let seg = Segment::new(a.at, b.at, origin, speed, if a.hold { speed } else { next })?;
            let finish = seg.position(b.at);
            origin = Ratio::reduced(finish.num, finish.den);
            segments.push(seg);
            speed = next;
        }
        ensure!(
            origin.nanos(fps) <= i128::from(u64::MAX),
            "ramp timestamp overflow"
        );
        Ok(Self {
            fps,
            offset,
            duration,
            segments,
            source_end: origin,
        })
    }

    fn position(&self, delta: u32) -> Ratio {
        let at = self.offset + delta;
        let i = self.segments.partition_point(|s| s.at <= at);
        self.segments[i - 1].position(at)
    }

    /// The full curve's exclusive end, rounded up before any conversion to
    /// seconds. A trimmed window still requires the tail of the source.
    fn required_source_frames(&self) -> u64 {
        // Segment construction bounds both positive terms by i64::MAX.
        (self.source_end.num as u64).div_ceil(self.source_end.den as u64)
    }
}

#[cfg(any(not(target_arch = "wasm32"), test))]
impl Ramp {
    /// Pictures hold the integer source ordinal for the entire shutter.
    /// Floor the rational position before rounding any timestamps.
    pub(crate) fn time(&self, delta: u32) -> Result<Duration> {
        ensure!(delta <= self.duration, "frame outside ramp window");
        Ok(self.fps.time(self.position(delta).ordinal()))
    }

    /// Source position for audio, with no intermediate frame or ns rounding.
    pub(crate) fn continuous_seconds(&self, delta: u32) -> Result<f64> {
        ensure!(delta <= self.duration, "frame outside ramp window");
        Ok(self.position(delta).seconds(self.fps))
    }

    /// Source time of both visible boundaries, before holding pictures.
    pub(crate) fn bounds(&self) -> (Duration, Duration) {
        let time = |i| Duration::from_nanos(self.position(i).nanos(self.fps) as u64);
        (time(0), time(self.duration))
    }

    /// Trimming cannot hide an out-of-bounds tail of the authored curve.
    pub(crate) fn check_source(&self, frames: u64) -> Result<()> {
        let end = self.source_end;
        ensure!(
            self.required_source_frames() <= frames,
            "ramp ends at source frame {}/{}, past {frames}",
            end.num,
            end.den
        );
        Ok(())
    }
}

/// Browser transfer format. Include the right boundary for continuous audio,
/// but only the first `duration` ordinals describe displayable pictures.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn browser_clock(
    json: &str,
    n: u32,
    d: u32,
    first: u32,
    duration: u32,
) -> Result<Vec<f64>> {
    ensure!(
        (1..=72_000).contains(&duration),
        "expected 1..72000 ramp frames"
    );
    let fps = FrameRate::new(n, d)?;
    let spec = serde_json::from_str(json).context("invalid ramp JSON")?;
    let ramp = Ramp::new(spec, fps, first, duration)?;
    let mut out = Vec::with_capacity(1 + 2 * (ramp.duration as usize + 1));
    // Even the maximum u32 source start plus i32::MAX frames at 16x
    // lies below 2^53, so every integer picture index is exact in JS.
    out.push(ramp.required_source_frames() as f64);
    for delta in 0..=ramp.duration {
        let p = ramp.position(delta);
        out.push(p.ordinal() as f64);
        out.push(p.seconds(ramp.fps));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn browser_pairs_match_native_boundaries_and_require_the_complete_source() -> Result<()> {
        let spec = json!({"offset":1,"sound":"varispeed","keys":[
            {"at":0,"speed":"1/2","hold":true},
            {"at":3,"speed":"2"},
            {"at":8,"speed":"1/2"}
        ]});
        let rate = FrameRate::new(30_000, 1001)?;
        let table = browser_clock(&spec.to_string(), 30_000, 1001, 7, 4)?;
        let ramp = Ramp::new(spec, rate, 7, 4)?;
        // Full source end = 7 + 3 * 1/2 + 5 * (2 + 1/2) / 2 = 14.75.
        assert_eq!(table.len(), 1 + 2 * 5);
        assert_eq!(table[0], 15.);
        assert!(ramp.check_source(14).is_err());
        ramp.check_source(15)?;
        for delta in 0..=4 {
            let i = 1 + 2 * delta as usize;
            assert_eq!(table[i], rate.frame_at(ramp.time(delta)?) as f64);
            assert_eq!(table[i + 1], ramp.continuous_seconds(delta)?);
        }
        Ok(())
    }

    #[test]
    fn browser_keeps_exact_ordinals_when_seconds_round_together() -> Result<()> {
        // With a large start the two final positions round to the same f64.
        // Their exact values straddle an integer by about 10^-12 frames.
        for (a, b, ordinal, required) in [
            ("999982/999983", "999985/999984", 65_537., 65_538.),
            ("999983/999984", "999984/999983", 65_538., 65_539.),
        ] {
            let spec = json!({"keys":[
                {"at":0,"speed":a,"hold":true},
                {"at":1,"speed":b,"hold":true},
                {"at":2,"speed":"1"}
            ]});
            let table = browser_clock(&spec.to_string(), 1, 1, 65_536, 2)?;
            assert_eq!(table[0], required);
            assert_eq!(table[5], ordinal);
            assert_eq!(table[6], 65_538.);
        }
        Ok(())
    }

    #[test]
    fn browser_validates_window_clock_and_json_before_expanding() -> Result<()> {
        let spec = json!({"keys":[{"at":0,"speed":"1"},{"at":72_001,"speed":"1"}]}).to_string();
        for (n, d, duration) in [(24, 1, 0), (24, 1, 72_001), (24, 0, 1), (241, 1, 1)] {
            assert!(browser_clock(&spec, n, d, 0, duration).is_err());
        }
        assert!(browser_clock("{", 24, 1, 0, 1).is_err());
        assert!(browser_clock("{}", 24, 1, 0, 1).is_err());
        let table = browser_clock(&spec, 24, 1, 0, 72_000)?;
        assert_eq!(table.len(), 144_003);
        assert_eq!(table[0], 72_001.);
        assert_eq!(&table[144_001..], &[72_000., 3000.]);
        // The exclusive endpoint may equal the number of available frames.
        let last = json!({"offset":72_000,"keys":[
            {"at":0,"speed":"1"},{"at":72_001,"speed":"1"}
        ]});
        assert_eq!(
            browser_clock(&last.to_string(), 1, 1, 0, 1)?,
            [72_001., 72_000., 72_000., 72_001., 72_001.]
        );
        Ok(())
    }

    #[test]
    fn integrate_both_slopes_then_trim_without_rebasing() -> Result<()> {
        let fps = FrameRate::new(30000, 1001)?;
        let ramp = Ramp::new(
            json!({"offset":1,"keys":[
                {"at":0,"speed":"1"},{"at":4,"speed":"3"},{"at":8,"speed":"1"}
            ]}),
            fps,
            2,
            6,
        )?;
        // Absolute source positions across the visible window in quarters.
        for (i, q) in [13, 20, 29, 40, 51, 60, 67].into_iter().enumerate() {
            let delta = i as u32;
            assert_eq!(ramp.time(delta)?, fps.time(q / 4));
            assert_eq!(ramp.continuous_seconds(delta)?, (q * 1001) as f64 / 120000.);
        }
        assert_eq!(
            ramp.bounds(),
            (
                Duration::from_nanos(13 * 1_001_000_000_000 / 120000),
                Duration::from_nanos(67 * 1_001_000_000_000 / 120000)
            )
        );
        assert!(ramp.time(7).is_err());
        assert!(ramp.continuous_seconds(7).is_err());
        assert!(ramp.check_source(17).is_err());
        ramp.check_source(18)
    }

    #[test]
    fn held_fractional_speeds_select_the_exact_picture_before_timestamp_rounding() -> Result<()> {
        let fps = FrameRate::new(24, 1)?;
        let ramp = Ramp::new(
            json!({"keys":[
                {"at":0,"speed":"999982/999983","hold":true},
                {"at":1,"speed":"999985/999984","hold":true},
                {"at":2,"speed":"1/16","hold":true}
            ]}),
            fps,
            0,
            2,
        )?;
        // The exact end lies just below 2. Both timestamps floor to the
        // same nanosecond, but only picture 1 lies inside the window.
        assert_eq!(ramp.bounds().1, fps.time(2));
        assert_eq!(ramp.time(1)?, fps.time(0));
        assert_eq!(ramp.time(2)?, fps.time(1));
        ramp.check_source(2)
    }

    #[test]
    fn reject_unsupported_curves_and_overflow() {
        let fps = FrameRate::new(24, 1).unwrap();
        let valid = json!({"keys":[{"at":0,"speed":"1/16"},{"at":1,"speed":"16"}]});
        for (field, v) in [
            ("speed", json!(1)),
            ("speed", json!("-1")),
            ("speed", json!("17")),
            ("speed", json!("1/17")),
            ("speed", json!("999999/1000001")),
            ("speed", json!("0/0")),
            ("speed", json!("0000000001")),
            ("at", json!(1)),
            ("hold", json!(null)),
            ("curve", json!("linear")),
        ] {
            let mut bad = valid.clone();
            bad["keys"][0][field] = v;
            assert!(Ramp::new(bad, fps, 0, 1).is_err());
        }
        for bad in [
            json!({"keys":[]}),
            json!({"keys":valid["keys"],"offset":1}),
            json!({"keys":valid["keys"],"sound":"pitch"}),
            json!({"keys":[{"at":0,"speed":"1"},{"at":2147483648u32,"speed":"1"}]}),
            json!({"keys":[{"at":0,"speed":"999982/999983"},
                {"at":2147483647,"speed":"999984/999985"}]}),
        ] {
            assert!(Ramp::new(bad, fps, 0, 1).is_err());
        }
        assert!(Ramp::new(valid, fps, 0, 1).is_ok());
    }
}

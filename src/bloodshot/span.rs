use super::*;

// Preserve stream ticks until the final project-frame rounding operation.
#[derive(Clone, Copy, Debug)]
pub(super) struct Span {
    pub(super) ticks: u64,
    pub(super) scale: u64,
}

impl Span {
    pub(super) fn pictures(n: u32, fps: FrameRate) -> Self {
        Self {
            ticks: u64::from(n) * u64::from(fps.denominator()),
            scale: u64::from(fps.numerator()),
        }
    }

    pub(super) fn frames(self, rate: FrameRate, tail: bool) -> Result<u32> {
        let ticks = u128::from(self.ticks) * u128::from(rate.numerator());
        let scale = u128::from(self.scale) * u128::from(rate.denominator());
        let count = if tail {
            ticks.div_ceil(scale)
        } else {
            ticks / scale
        };
        ensure!(count > 0, "source shorter than one project frame");
        count
            .try_into()
            .context("source duration exceeds frame range")
    }

    pub(super) fn decimal(text: &str) -> Option<Self> {
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        let scale = 10u64.checked_pow(fraction.len().try_into().ok()?)?;
        let ticks = format!("{whole}{fraction}").parse().ok()?;
        (ticks > 0).then_some(Self { ticks, scale })
    }

    fn timestamp(text: &str) -> Option<Self> {
        // Matroska frequently records durations in per-stream tags while
        // the container time includes a longer audio track.
        let (hours, rest) = text.split_once(':')?;
        let (minutes, seconds) = rest.split_once(':')?;
        let minutes = hours
            .parse::<u64>()
            .ok()?
            .checked_mul(60)?
            .checked_add(minutes.parse().ok()?)?;
        let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
        let seconds = minutes.checked_mul(60)?.checked_add(whole.parse().ok()?)?;
        Self::decimal(&format!("{seconds}.{fraction}"))
    }

    pub(super) fn probe(stream: &Value, container: &Value) -> Option<Self> {
        if let Some(ticks) = stream["duration_ts"].as_u64().filter(|&n| n > 0)
            && let Some((n, d)) = stream["time_base"].as_str().and_then(|s| s.split_once('/'))
            && let (Ok(n), Ok(scale)) = (n.parse::<u64>(), d.parse::<u64>())
            && n > 0
            && scale > 0
        {
            return Some(Self {
                ticks: ticks.checked_mul(n)?,
                scale,
            });
        }
        stream["duration"]
            .as_str()
            .and_then(Self::decimal)
            .or_else(|| {
                stream["tags"]["DURATION"]
                    .as_str()
                    .and_then(Self::timestamp)
            })
            .or_else(|| container["duration"].as_str().and_then(Self::decimal))
    }

    /// Compare rational source endpoints in subframes. A moving clip
    /// normally consumes its whole last interval. At unit speed a final
    /// movie picture may have only a fraction of that interval left.
    pub(super) fn check(
        self,
        rate: FrameRate,
        clip: &Clip,
        n: i64,
        d: u32,
        picture: bool,
    ) -> Result<()> {
        let ticks = u128::from(self.ticks) * u128::from(rate.numerator()) * u128::from(d);
        let scale = u128::from(self.scale) * u128::from(rate.denominator());
        let first = u128::from(clip.first) * u128::from(d);
        ensure!(
            first <= ticks.saturating_sub(1) / scale,
            "source start is outside media"
        );
        if n <= 0 {
            return Ok(());
        }
        let step = n as u128;
        let end = first + step * u128::from(clip.duration);
        let tail = picture && step == u128::from(d) && end - step <= (ticks - 1) / scale;
        let limit = ticks / scale;
        ensure!(
            tail || end <= limit,
            "clip exceeds source duration at this speed (maximum {} frames)",
            (limit - first) / step
        );
        Ok(())
    }
}

//! Movie presentation times, in decode output order. Keep integer ticks until
//! conversion to timeline nanoseconds to avoid ffprobe's decimal rounding.
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

pub(crate) struct PictureTimes {
    pub starts: Vec<u64>,
    tolerance: u64,
}

impl PictureTimes {
    pub fn probe(path: &Path) -> Result<Self> {
        let mut probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file,pipe",
                "-format_whitelist",
                "mov,matroska,avi,gif",
                "-select_streams",
                "v:0",
                "-show_frames",
                "-show_entries",
                "frame=best_effort_timestamp:stream=time_base:frame_side_data=",
                "-of",
                "compact=p=0:nk=0",
                "-i",
            ])
            .arg(path)
            .stdout(Stdio::piped())
            .spawn()
            .context("probing movie pictures")?;
        let stream = probe.stdout.take().context("no movie index")?;
        let mut input = BufReader::new(stream.take(128 * 1024 * 1024));
        let result = Self::parse(&mut input);
        if result.is_err() || input.get_ref().limit() == 0 {
            let _ = probe.kill();
        }
        let status = probe.wait()?;
        ensure!(input.get_ref().limit() > 0, "oversize movie index");
        let times = result?;
        ensure!(status.success(), "cannot index movie pictures");
        Ok(times)
    }

    fn parse(mut input: impl BufRead) -> Result<Self> {
        let mut ticks: Vec<i64> = Vec::new();
        let mut base = None;
        let mut line = String::new();
        loop {
            line.clear();
            if input.read_line(&mut line)? == 0 {
                break;
            }
            for item in line.trim_end().split('|') {
                if let Some(raw) = item.strip_prefix("best_effort_timestamp=") {
                    let t = raw
                        .parse()
                        .context("missing movie presentation timestamp")?;
                    ensure!(
                        ticks.len() < 1_000_000 && ticks.last().is_none_or(|&prev| t > prev),
                        "invalid or excessive picture timestamps"
                    );
                    ticks.push(t);
                } else if let Some(raw) = item.strip_prefix("time_base=") {
                    let (n, d) = raw.split_once('/').context("invalid movie time base")?;
                    base = Some((n.parse::<u32>()?, d.parse::<u32>()?));
                }
            }
        }
        let (n, d) = base.context("missing movie time base")?;
        ensure!(n > 0 && d > 0, "invalid movie time base");
        let first = *ticks.first().context("no movie pictures")?;
        let starts = ticks
            .into_iter()
            .map(|t| {
                let ns =
                    u128::from(t.abs_diff(first)) * u128::from(n) * 1_000_000_000 / u128::from(d);
                u64::try_from(ns).context("movie timestamp overflow")
            })
            .collect::<Result<_>>()?;
        // WebM/Matroska round presentation times to the nearest millisecond.
        // E.g. the second 48 fps picture starts at 21 ms instead of 20.833 ms.
        let tolerance = if u64::from(n) * 1000 == u64::from(d) {
            510_000
        } else {
            0
        };
        Ok(Self { starts, tolerance })
    }

    pub fn ordinal(&self, time: Duration) -> u64 {
        let t = time.as_nanos() + u128::from(self.tolerance);
        self.starts.partition_point(|&start| u128::from(start) <= t) as u64 - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn index(ticks: &[i64], den: u32) -> Result<PictureTimes> {
        let mut data = String::new();
        for t in ticks {
            data.push_str(&format!("best_effort_timestamp={t}\n"));
        }
        data.push_str(&format!("time_base=1/{den}\n"));
        PictureTimes::parse(data.as_bytes())
    }

    #[test]
    fn continuous_half_speed_on_24_fps_preserves_all_48_fps_pictures() {
        for movie in [
            index(&[0, 1, 2, 3, 4], 48).unwrap(),
            index(&[0, 21, 42, 63, 83], 1000).unwrap(),
        ] {
            for frame in (0..5).rev() {
                assert_eq!(
                    movie.ordinal(Duration::from_nanos(frame * 1_000_000_000 / 48)),
                    frame
                );
            }
        }
    }

    #[test]
    fn variable_rate_uses_previous_picture_relative_to_first_pts() {
        let movie = index(&[-10, -8, -1, 0], 24).unwrap();
        assert_eq!(movie.starts, [0, 83_333_333, 375_000_000, 416_666_666]);
        for (time, expected) in [
            (83_333_332, 0),
            (83_333_333, 1),
            (374_999_999, 1),
            (375_000_000, 2),
            (999_999_999, 3),
        ] {
            assert_eq!(movie.ordinal(Duration::from_nanos(time)), expected);
        }
        assert!(index(&[1, 1], 24).is_err());
        assert!(index(&[], 24).is_err());
        assert!(index(&[1], 0).is_err());
    }
}

//! Presentation order comes from the native plate index. Apply the
//! project's coarse-container tolerance only to time-based seeks.
use super::*;
use crate::plate::timing::PictureTimes;
use std::process::Command;

pub(super) struct Index {
    pub size: [u32; 2],
    pub starts: Vec<u64>,
    bias: u64,
}

impl Index {
    pub fn probe(path: &Path, rate: FrameRate) -> Result<Self> {
        let before = fs::metadata(path)?;
        let info = probe(path)?;
        let size = display_size(&info)?;
        let starts = PictureTimes::probe(path)?.starts;
        let after = fs::metadata(path)?;
        ensure!(
            before.len() == after.len() && before.modified()? == after.modified()?,
            "movie changed while probing timestamps"
        );
        let bias = bias(&info, &starts, rate);
        Ok(Self { size, starts, bias })
    }
    pub fn ordinal(&self, ns: u128) -> u64 {
        self.starts
            .partition_point(|&t| u128::from(t) <= ns + u128::from(self.bias)) as u64
            - 1
    }
}

pub(super) fn dimensions(path: &Path) -> Result<[u32; 2]> {
    if let Ok((w, h)) = image::image_dimensions(path) {
        return Ok([w, h]);
    }
    display_size(&probe(path)?)
}

fn probe(path: &Path) -> Result<Value> {
    let output=Command::new("ffprobe").args([
        "-v","error","-protocol_whitelist","file,pipe","-select_streams","v:0","-show_entries",
        "stream=width,height,sample_aspect_ratio,time_base,avg_frame_rate,r_frame_rate:stream_side_data=rotation:format=format_name",
        "-of","json","-i"
    ]).arg(path).output().context("ffprobe required to inspect source media")?;
    ensure!(output.status.success(), "cannot probe {}", path.display());
    let doc: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(!doc["streams"][0].is_null(), "expected a visual layer");
    Ok(doc)
}

fn ratio(v: &Value, separator: char) -> Option<(u64, u64)> {
    let (n, d) = v.as_str()?.split_once(separator)?;
    let (n, d) = (
        u64::from(n.parse::<u32>().ok()?),
        u64::from(d.parse::<u32>().ok()?),
    );
    (n > 0 && d > 0).then_some((n, d))
}

fn display_size(info: &Value) -> Result<[u32; 2]> {
    let stream = &info["streams"][0];
    let mut width = stream["width"].as_u64().context("missing video width")?;
    let mut height = stream["height"].as_u64().context("missing video height")?;
    ensure!(width > 0 && height > 0, "empty source image");
    if let Some((n, d)) = ratio(&stream["sample_aspect_ratio"], ':')
        && n != d
    {
        width = width.checked_mul(n).context("display width overflow")?;
        height = height.checked_mul(d).context("display height overflow")?;
        let (mut a, mut b) = (width, height);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        width /= a;
        height /= a;
    }
    if stream["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|item| {
            item["rotation"]
                .as_i64()
                .is_some_and(|angle| angle % 180 != 0)
        })
    {
        std::mem::swap(&mut width, &mut height);
    }
    Ok([width.try_into()?, height.try_into()?])
}

fn bias(info: &Value, starts: &[u64], fps: FrameRate) -> u64 {
    let stream = &info["streams"][0];
    let Some((n, d)) = ratio(&stream["time_base"], '/') else {
        return 0;
    };
    let ticks_per_frame = |num: u64, den: u64| (d * den).is_multiple_of(n * num);
    let (num, den) = (u64::from(fps.numerator()), u64::from(fps.denominator()));
    let source =
        ratio(&stream["avg_frame_rate"], '/').or_else(|| ratio(&stream["r_frame_rate"], '/'));
    if (info["format"]["format_name"] == "matroska,webm" || n * 1000 == d)
        && n * 1000 <= d
        && (!ticks_per_frame(num, den) || source.is_some_and(|(a, b)| !ticks_per_frame(a, b)))
    {
        return (1_000_000_000 * n).div_ceil(d) + 1;
    }
    if d.is_multiple_of(1000 * n)
        && !(den * 1000).is_multiple_of(num)
        && quantized(&starts[..starts.len().min(16)], num, den)
    {
        return 1_000_001;
    }
    0
}

// Some remuxers retain whole-millisecond PTS on a finer timebase.
// Reject VFR material by checking the first steps and the line through
// the first and last samples. Only overshooting boundaries need a bias.
fn quantized(starts: &[u64], num: u64, den: u64) -> bool {
    if starts.len() < 2 || starts[0] != 0 || starts.iter().any(|t| !t.is_multiple_of(1_000_000)) {
        return false;
    }
    let m = starts.len() as u64 - 1;
    let span = starts[starts.len() - 1] / 1_000_000;
    let (mut low, mut high) = (u64::MAX, 0);
    let mut bias = false;
    for (i, pair) in starts.windows(2).enumerate() {
        let step = (pair[1] - pair[0]) / 1_000_000;
        low = low.min(step);
        high = high.max(step);
        let ms = pair[1] / 1_000_000;
        if low == 0 || high - low > 1 || (ms * m).abs_diff((i as u64 + 1) * span) > m {
            return false;
        }
        let rem = u128::from(ms) * u128::from(num) % u128::from(1000 * den);
        bias |= rem > 0 && rem < u128::from(num);
    }
    bias
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coarse_clock_bias_requires_rounding() {
        let stream =
            serde_json::json!({"streams":[{"time_base":"1/1000","avg_frame_rate":"25/1"}]});
        assert_eq!(bias(&stream, &[], FrameRate::new(25, 1).unwrap()), 0);
        assert_eq!(
            bias(&stream, &[], FrameRate::new(24, 1).unwrap()),
            1_000_001
        );
        assert!(quantized(&[0, 42_000_000, 83_000_000], 24, 1));
        assert!(!quantized(&[0, 42_000_000, 103_000_000], 24, 1));
    }
}

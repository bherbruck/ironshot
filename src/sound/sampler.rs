//! Offline one-shots from user-selected PCM. Event timing is random access,
//! so frame extracts can start in the middle of overlapping tails.
use super::*;
use ironshot::edit::{BeatGrid, Sample};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Trigger {
    frame: Option<u32>,
    beat: Option<f64>,
    sample: Option<u64>,
    pan: Option<f32>,
    pitch: Option<f64>,
    #[serde(default)]
    gain_db: f32,
}

#[derive(Clone, Copy)]
struct Pan(Option<[f32; 2]>);

impl Pan {
    fn new(value: Option<f32>) -> Result<Self> {
        let Some(pan) = value else {
            return Ok(Self(None));
        };
        ensure!((-1.0..=1.0).contains(&pan), "pan must be in -1..1");
        let angle = (1. + pan) * std::f32::consts::FRAC_PI_4;
        let (r, l) = angle.sin_cos();
        Ok(Self(Some([l.max(0.), r.max(0.)])))
    }

    fn apply(self, stereo: [f32; 2]) -> [f32; 2] {
        // An explicit pan treats this as a point source. The normalized
        // mid channel preserves a dual-mono signal at center.
        let Some(gains) = self.0 else {
            return stereo;
        };
        let mid = (stereo[0] + stereo[1]) * std::f32::consts::FRAC_1_SQRT_2;
        gains.map(|g| mid * g)
    }
}

struct Hit {
    at: u64,
    pitch: f64,
    pan: Pan,
    gain: f32,
    /// Latest end among this hit and all earlier hits.
    tail: u64,
}

pub(super) struct Voice {
    source: usize,
    pan: Pan,
    envelope: envelope::Envelope,
    sample_origin: Option<i128>,
    fader: ironshot::master::mix::Fader,
    offset: usize,
    hits: Vec<Hit>,
}

impl Voice {
    pub fn compile(strip: &Strip, source: usize, pcm: &[[f32; 2]], fps: FrameRate) -> Result<Self> {
        let pan = Pan::new(strip.pan)?;
        let envelope = envelope::Envelope::new(strip, fps)?;
        // A v1 sample offset selects an integer source sample at the clip
        // in-point. Anchor once, then advance by one per output sample.
        let sample_origin = strip.audio_offset_samples.map(|shift| {
            let seconds = strip.offset + strip.keys.first().map_or(0., |key| key.1);
            let source = (seconds * f64::from(RATE)).round_ties_even() as i64;
            i128::from(source) + i128::from(shift) - i128::from(boundary(strip.start, fps))
        });
        let fader = routing::strip_fader(strip, fps)?;
        let mut offset = (strip.offset * f64::from(RATE)).round() as usize;
        let Some(events) = &strip.triggers else {
            ensure!(
                strip.bpm.is_none() && !strip.align_onset,
                "bpm and align_onset require triggers"
            );
            return Ok(Self {
                source,
                pan,
                envelope,
                sample_origin,
                fader,
                offset,
                hits: vec![],
            });
        };
        ensure!(
            strip.keys.is_empty() && strip.audio_offset_samples.is_none(),
            "source keys and audio_offset_samples cannot combine with triggers"
        );
        ensure!(
            !events.is_empty() && events.len() <= 65_536,
            "expected 1..65536 triggers"
        );
        ensure!(offset < pcm.len(), "trigger offset exceeds decoded sample");
        if strip.align_onset {
            let peak = |[l, r]: &[f32; 2]| l.abs().max(r.abs());
            let source = &pcm[offset..];
            let limit = source.iter().map(peak).fold(0., f32::max) * 0.1;
            offset += source.iter().position(|s| peak(s) >= limit).unwrap_or(0);
        }
        let tempo = strip.bpm.map(BeatGrid::new).transpose()?;
        let begin = boundary(strip.start, fps);
        let end = boundary(strip.end, fps);
        let mut hits = Vec::with_capacity(events.len());
        for event in events {
            let at = match (event.frame, event.beat, event.sample) {
                (Some(f), None, None) if f < strip.end - strip.start => {
                    boundary(strip.start + f, fps)
                }
                (None, Some(beat), None) => begin.saturating_add(
                    tempo
                        .context("beat trigger requires bpm")?
                        .sample(beat, RATE)?,
                ),
                (None, None, Some(i)) => begin.saturating_add(i),
                _ => anyhow::bail!("each trigger needs exactly one local frame, sample or beat"),
            };
            ensure!(at < end, "trigger outside sound strip");
            let pitch = event.pitch.unwrap_or(1.);
            ensure!(
                (0.125..=8.).contains(&pitch),
                "trigger pitch must be in 0.125..8"
            );
            let length = ((pcm.len() - offset) as f64 / pitch).ceil() as u64;
            hits.push(Hit {
                at,
                pitch,
                pan: Pan::new(event.pan.or(strip.pan))?,
                gain: gain(event.gain_db)?,
                tail: at + length,
            });
        }
        hits.sort_by_key(|hit| hit.at);
        let mut tail = 0;
        for hit in &mut hits {
            tail = tail.max(hit.tail);
            hit.tail = tail;
        }
        Ok(Self {
            source,
            pan,
            envelope,
            sample_origin,
            fader,
            offset,
            hits,
        })
    }

    pub fn read(&self, buffers: &[Vec<[f32; 2]>], index: u64, mut sample: Sample) -> [f32; 2] {
        sample.gain *= self.envelope.sample(index);
        self.fader
            .apply(index, self.play(&buffers[self.source], index, sample))
    }

    fn play(&self, samples: &[[f32; 2]], index: u64, sample: Sample) -> [f32; 2] {
        if self.hits.is_empty() {
            if let Some(origin) = self.sample_origin {
                let at = origin + i128::from(index);
                let pair = usize::try_from(at)
                    .ok()
                    .and_then(|i| samples.get(i))
                    .copied()
                    .unwrap_or_default();
                return self.pan.apply(pair.map(|x| x * sample.gain));
            }
            return self.pan.apply(
                Pcm {
                    samples,
                    sample_rate: RATE,
                }
                .read(sample),
            );
        }
        let mut out = [0.; 2];
        let count = self.hits.partition_point(|hit| hit.at <= index);
        for hit in self.hits[..count].iter().rev() {
            if hit.tail <= index {
                break;
            }
            let pos = self.offset as f64 + (index - hit.at) as f64 * hit.pitch;
            let i = pos as usize;
            let Some(a) = samples.get(i) else {
                continue;
            };
            let b = samples.get(i + 1).unwrap_or(&[0.; 2]);
            let t = pos.fract() as f32;
            let value = hit
                .pan
                .apply(std::array::from_fn(|c| a[c] * (1. - t) + b[c] * t));
            for channel in 0..2 {
                out[channel] += value[channel] * hit.gain;
            }
        }
        out.map(|v| v * sample.gain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panning_keeps_mid_power_and_bypass_keeps_stereo() {
        assert_eq!(Pan::new(None).unwrap().apply([1., -1.]), [1., -1.]);
        for p in [-1., -0.25, 0., 0.75, 1.] {
            let [l, r] = Pan::new(Some(p)).unwrap().apply([0.5; 2]);
            assert!((l * l + r * r - 0.5).abs() < 1e-6);
        }
        assert!(Pan::new(Some(f32::NAN)).is_err());
    }

    #[test]
    fn a_short_hit_does_not_hide_a_longer_tail_when_seeking() {
        let strip: Strip = serde_json::from_str(
            r#"{
            "input":"impulse.wav","start":0,"end":24,
            "triggers":[{"sample":2,"pitch":4},{"sample":0}]
        }"#,
        )
        .unwrap();
        let mut impulse = vec![[0.; 2]; 16];
        impulse[8] = [0.25, -0.5];
        let voice = Voice::compile(&strip, 0, &impulse, FrameRate::new(24, 1).unwrap()).unwrap();
        let buffers = [impulse];
        let mut track = Track::default();
        track
            .push(Clip::new(0, Duration::ZERO..Duration::from_secs(1)))
            .unwrap();
        let read = |i| {
            let sample = track.audio_samples(i, RATE).unwrap().next().unwrap();
            voice.read(&buffers, i, sample)
        };
        assert_eq!(read(8), [0.25, -0.5]);
        assert_eq!(read(4), [0.25, -0.5]);
        assert_eq!(read(16), [0.; 2]);
        assert_eq!(read(8), [0.25, -0.5]);
    }
}

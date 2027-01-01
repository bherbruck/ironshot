//! Per-strip detectors read the selected track before any ducking, after
//! source processing and fades. Hence track order cannot introduce feedback.

use super::*;
use ironshot::master::{DuckConfig, Ducker};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Duck {
    track: usize,
    depth_db: Option<f32>,
    threshold_dbfs: Option<f32>,
    lookahead_ms: Option<f32>,
    attack_ms: Option<f32>,
    release_ms: Option<f32>,
}

pub(super) struct Sidechain {
    track: usize,
    detector: Ducker,
    next: u64,
}

impl Sidechain {
    pub fn new(spec: &Duck, track: usize, args: &Args, start: u32) -> Result<Self> {
        ensure!(
            spec.track < args.sound.len() && spec.track != track,
            "duck.track must name a different, zero-based sound track"
        );
        let first = args.sound[spec.track]
            .first()
            .context("sidechain track is empty")?;
        let defaults = DuckConfig::default();
        let settings = DuckConfig {
            depth_db: spec.depth_db.unwrap_or(defaults.depth_db),
            threshold_dbfs: spec.threshold_dbfs.unwrap_or(defaults.threshold_dbfs),
            lookahead_ms: spec.lookahead_ms.unwrap_or(defaults.lookahead_ms),
            attack_ms: spec.attack_ms.unwrap_or(defaults.attack_ms),
            release_ms: spec.release_ms.unwrap_or(defaults.release_ms),
        };
        ensure!(
            settings.lookahead_ms <= 5000.,
            "lookahead_ms exceeds 5 seconds"
        );
        Ok(Self {
            track: spec.track,
            detector: Ducker::new(settings)?,
            next: boundary(start.max(first.start), args.rate()?),
        })
    }

    pub fn gain(&mut self, index: u64, mix: &Mixer) -> Result<f32> {
        let key = &mix.timeline.tracks[self.track];
        let mut gain = 1.;
        // On a partial export, rebuild the same state from strip start. There
        // is no chunk boundary reset or dependence on the selected output end.
        let horizon = index + self.detector.lookahead() as u64;
        while self.next <= horizon {
            let mut input = [0.; 2];
            for sample in key.audio_samples(self.next, RATE)? {
                let values = mix.voices[sample.source].read(&mix.buffers, self.next, sample);
                input[0] += values[0];
                input[1] += values[1];
            }
            gain = self.detector.advance(input) as f32;
            self.next += 1;
        }
        Ok(gain)
    }
}

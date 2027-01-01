//! Stereo mixing and mastering for supplied 48 kHz PCM.
//!
//! Each frame contains left and right floating-point samples. A magnitude
//! of 1.0 is full scale. Decode and resample before calling this module.
//! Mastering preserves frame count and alignment. For automation, routing,
//! dynamics and time-based effects, process the inputs through [`mix`] first.
//!
//! ```
//! use ironshot::master::{normalize, MasterError};
//! fn finish(pcm: &mut [[f32; 2]]) -> Result<(), MasterError> {
//!     let report = normalize(pcm, -16.0, -1.5)?;
//!     assert!(report.after.true_peak_dbtp <= -1.5);
//!     Ok(())
//! }
//! ```

mod meter;
pub mod mix;
#[cfg(test)]
mod tests;

use thiserror::Error;

/// The required sample rate for meter coefficients and time constants.
pub const RATE: usize = 48_000;
const SLICE: usize = RATE / 1000;

#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
pub enum MasterError {
    #[error("non-finite PCM sample at stereo frame {0}")]
    Sample(usize),
    #[error("target loudness must be between -70 and 0 LUFS")]
    Target,
    #[error("peak ceiling must be between -120 and 0 dBTP")]
    Ceiling,
    #[error("invalid ducking parameters")]
    Ducking,
}

/// ITU-R BS.1770 stereo program measurements. Peak readings are negative
/// infinity for silence. Both channels contribute equally to loudness.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Meter {
    pub frames: usize,
    /// None if there is no complete 400 ms window above the absolute gate.
    pub integrated_lufs: Option<f32>,
    pub sample_peak_dbfs: f32,
    /// Maximum across the original samples and the 4× interpolated waveform.
    pub true_peak_dbtp: f32,
    /// Individual channel values strictly outside the full-scale range.
    pub clipped_samples: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Report {
    pub before: Meter,
    pub after: Meter,
    /// Uniform loudness correction in dB before peak control.
    pub gain_db: f32,
    /// Greatest attenuation applied by peak control, expressed as positive dB.
    pub reduction_db: f32,
}

fn validate(samples: &[[f32; 2]]) -> Result<(), MasterError> {
    if let Some(i) = samples
        .iter()
        .position(|[l, r]| !l.is_finite() || !r.is_finite())
    {
        return Err(MasterError::Sample(i));
    }
    Ok(())
}

/// Measure K-weighted integrated loudness with 75% overlap, a -70 LUFS
/// absolute gate and a second gate 10 LU below the first pass. Incomplete
/// final windows are excluded from loudness and included in both peak meters.
pub fn measure(samples: &[[f32; 2]]) -> Result<Meter, MasterError> {
    meter::analyze(samples, None)
}

fn amplitude(db: f32) -> f64 {
    10_f64.powf(f64::from(db) / 20.0)
}

fn scale(frame: &mut [f32; 2], gain: f64) {
    for channel in frame {
        *channel = (f64::from(*channel) * gain) as f32;
    }
}

/// Apply gated loudness correction and stereo-linked peak control.
/// The peak ceiling takes priority over integrated loudness. Check
/// [Report::after] for the achieved loudness. Ungated or sub-400 ms inputs
/// receive peak protection only. Inputs are validated before any mutation.
///
/// The ceiling applies to this PCM output. A lossy encoder can introduce
/// further peaks, so leave headroom and recheck decoded delivery files.
pub fn normalize(
    samples: &mut [[f32; 2]],
    target_lufs: f32,
    ceiling_dbtp: f32,
) -> Result<Report, MasterError> {
    if !(-70.0..=0.0).contains(&target_lufs) {
        return Err(MasterError::Target);
    }
    if !(-120.0..=0.0).contains(&ceiling_dbtp) {
        return Err(MasterError::Ceiling);
    }
    let mut peaks = vec![0.0; samples.len().div_ceil(SLICE)];
    let before = meter::analyze(samples, Some(&mut peaks))?;
    let gain_db = before.integrated_lufs.map_or(0.0, |l| target_lufs - l);
    let gain = amplitude(gain_db);
    let ceiling = amplitude(ceiling_dbtp);
    let mut minimum_gain = gain;
    if peaks.iter().any(|p| p * gain > ceiling) {
        minimum_gain = limit(samples, &mut peaks, gain, ceiling);
    } else if gain != 1.0 {
        for frame in samples.iter_mut() {
            scale(frame, gain);
        }
    } else {
        return Ok(Report {
            before,
            after: before,
            gain_db,
            reduction_db: 0.0,
        });
    }
    let mut after = measure(samples)?;
    // A time-varying gain can change intersample extrema. Verify the
    // reconstructed waveform, and trim the whole recording if necessary.
    if after.true_peak_dbtp > ceiling_dbtp {
        let trim = amplitude(ceiling_dbtp - after.true_peak_dbtp - 0.0001);
        for frame in samples.iter_mut() {
            scale(frame, trim);
        }
        minimum_gain *= trim;
        after = measure(samples)?;
    }
    Ok(Report {
        before,
        after,
        gain_db,
        reduction_db: meter::db(gain / minimum_gain),
    })
}

// One demand per millisecond keeps working storage small. Both endpoints
// of each interpolated segment are bounded by that segment's peak demand.
fn limit(samples: &mut [[f32; 2]], peaks: &mut [f64], gain: f64, ceiling: f64) -> f64 {
    const LOOKAHEAD: usize = 5;
    let release = (-1.0_f64 / 80.).exp();
    let mut previous = gain;
    for p in peaks.iter_mut() {
        let cap = if *p * gain > ceiling {
            ceiling / *p
        } else {
            gain
        };
        *p = cap.min(previous * release + gain * (1.0 - release));
        previous = *p;
    }
    // Ramp down ahead of future transients. Reading only future values
    // allows us to reuse the peak array in place.
    for i in 0..peaks.len() {
        let mut cap = peaks[i];
        for (offset, &future) in peaks[i + 1..].iter().take(LOOKAHEAD).enumerate() {
            let t = (offset + 1) as f64 / (LOOKAHEAD + 1) as f64;
            cap = cap.min(future + (gain - future) * t);
        }
        peaks[i] = cap;
    }
    let mut start = peaks[0];
    let mut minimum = start;
    for (i, chunk) in samples.chunks_mut(SLICE).enumerate() {
        let end = peaks[i].min(peaks.get(i + 1).copied().unwrap_or(peaks[i]));
        minimum = minimum.min(end);
        for (j, frame) in chunk.iter_mut().enumerate() {
            let t = j as f64 / SLICE as f64;
            scale(frame, start + (end - start) * t);
        }
        start = end;
    }
    minimum
}

/// Lookahead sidechain settings. Defaults match Bloodshot's DuckConfig.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DuckConfig {
    /// Maximum attenuation. Both +8 and -8 request eight decibels of reduction.
    pub depth_db: f32,
    pub threshold_dbfs: f32,
    pub lookahead_ms: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

impl Default for DuckConfig {
    fn default() -> Self {
        Self {
            depth_db: -8.0,
            threshold_dbfs: -34.0,
            lookahead_ms: 8.0,
            attack_ms: 6.0,
            release_ms: 130.0,
        }
    }
}

/// Stateful 48 kHz detector for streaming ducking. Advance it in sidechain
/// order, including the lookahead samples before emitting the first bed frame.
/// Preserve the detector across blocks. The gain applies to both channels.
#[derive(Debug, Clone)]
pub struct Ducker {
    depth: f64,
    threshold: f64,
    lookahead: usize,
    attack: f64,
    release: f64,
    rise: f64,
    fall: f64,
    envelope: f64,
    attenuation: f64,
}

impl Ducker {
    pub fn new(settings: DuckConfig) -> Result<Self, MasterError> {
        let DuckConfig {
            depth_db,
            threshold_dbfs,
            lookahead_ms,
            attack_ms,
            release_ms,
        } = settings;
        if !depth_db.is_finite()
            || !threshold_dbfs.is_finite()
            || [lookahead_ms, attack_ms, release_ms]
                .iter()
                .any(|&ms| !ms.is_finite() || ms < 0.)
        {
            return Err(MasterError::Ducking);
        }
        let pole = |ms: f32| {
            if ms == 0. {
                0.
            } else {
                (-1. / (f64::from(ms) * SLICE as f64)).exp()
            }
        };
        Ok(Self {
            depth: f64::from(depth_db.abs()),
            threshold: f64::from(threshold_dbfs),
            lookahead: (f64::from(lookahead_ms) * SLICE as f64).round() as usize,
            attack: pole(attack_ms),
            release: pole(release_ms),
            rise: pole(1.),
            fall: pole(18.),
            envelope: 0.,
            attenuation: 0.,
        })
    }

    /// Number of 48 kHz stereo frames to read ahead.
    pub fn lookahead(&self) -> usize {
        self.lookahead
    }

    /// Consume one detector frame and return the linear gain for the bed.
    /// Missing or non-finite frames are treated as silence.
    pub fn advance(&mut self, [l, r]: [f32; 2]) -> f64 {
        let power = 0.5 * (f64::from(l).powi(2) + f64::from(r).powi(2));
        let power = if power.is_finite() { power } else { 0. };
        let coeff = if power > self.envelope {
            self.rise
        } else {
            self.fall
        };
        self.envelope = power + coeff * (self.envelope - power);
        let db = 10. * self.envelope.log10();
        let t = ((db - self.threshold + 3.) / 9.).clamp(0., 1.);
        let reduction = self.depth * t * t * (3. - 2. * t);
        let coeff = if reduction > self.attenuation {
            self.attack
        } else {
            self.release
        };
        self.attenuation = reduction + coeff * (self.attenuation - reduction);
        10_f64.powf(-self.attenuation / 20.)
    }
}

/// Lower a stereo bed in response to a separate voice or effects track.
/// The tracks start together. Missing sidechain frames count as silence.
/// No sidechain audio is mixed into the bed.
///
/// The 9 dB smooth knee starts 3 dB below the threshold and reaches full
/// attenuation 6 dB above it. Both channels share one power detector.
pub fn duck(
    bed: &mut [[f32; 2]],
    sidechain: &[[f32; 2]],
    settings: DuckConfig,
) -> Result<(), MasterError> {
    let mut detector = Ducker::new(settings)?;
    validate(bed)?;
    validate(sidechain)?;
    if settings.depth_db == 0. || sidechain.is_empty() {
        return Ok(());
    }
    let mut keys = sidechain.iter().copied();
    for _ in 0..detector.lookahead().min(sidechain.len()) {
        detector.advance(keys.next().unwrap());
    }
    for frame in bed {
        scale(frame, detector.advance(keys.next().unwrap_or_default()));
    }
    Ok(())
}

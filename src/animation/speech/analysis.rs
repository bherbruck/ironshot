//! Envelope and source features at 100 Hz. Frame positions remain absolute
//! when pauses are removed, so a seek never depends on accumulated rounding.

use super::{Config, SpeechError};

#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    pub at: usize,
    /// Log RMS above the adaptive gate, scaled to the loud speech range.
    pub energy: f32,
    /// Strength of periodic excitation in the local speech window.
    pub voiced: f32,
    /// Fraction of the spectrum weighted toward rapid changes.
    pub bright: f32,
}

// Normalized cross correlation over a fixed 20 ms window. A 4 kHz
// analysis stream keeps the inner loop small. Lags cover 65..400 Hz.
fn periodicity(data: &[f32]) -> f32 {
    let mut best = 0_f32;
    for lag in 10..=61 {
        let mut energy = 0.;
        let mut cross = 0.;
        for i in 0..80 {
            let (a, b) = (data[i], data[i + lag]);
            energy += a * a + b * b;
            cross += a * b;
        }
        best = best.max(2. * cross / (energy + 1e-20));
    }
    best.clamp(0., 1.)
}

/// Measure energy after DC rejection. Box averages for the correlation
/// stream also let us estimate brightness as the residual high band.
/// Energy itself uses every input sample, including unvoiced consonants.
fn features(pcm: &[f32], rate: usize) -> Result<Vec<Frame>, SpeechError> {
    let count = (pcm.len() as u64 * 100).div_ceil(rate as u64) as usize;
    let mut low = vec![0.; 50];
    let mut frames = Vec::with_capacity(count);
    let alpha = 1. - (-std::f32::consts::TAU * 70. / rate as f32).exp();
    let mut dc = 0.;
    let mut cursor = 0;
    for at in 0..count {
        let mut total = 0.;
        let mut band = 0.;
        let begin = cursor;
        for j in 0..40 {
            let next = (((at * 40 + j + 1) as u64 * rate as u64) / 4000) as usize;
            let end = next.min(pcm.len());
            let mut sum = 0.;
            for &x in &pcm[cursor..end] {
                if !x.is_finite() {
                    return Err(SpeechError::Audio);
                }
                // Protect energy sums from finite float outliers in raw PCM.
                let x = x.clamp(-16., 16.);
                dc += alpha * (x - dc);
                let filtered = x - dc;
                sum += filtered;
                total += filtered * filtered;
            }
            let value = sum / (end - cursor).max(1) as f32;
            low.push(value);
            band += value * sum;
            cursor = end;
        }
        frames.push(Frame {
            at,
            energy: 10. * (total / (cursor - begin).max(1) as f32).max(1e-15).log10(),
            bright: (1. - band / total.max(1e-20)).clamp(0., 1.).sqrt(),
            voiced: 0.,
        });
    }
    low.resize(low.len() + 51, 0.);
    for frame in &mut frames {
        frame.voiced = periodicity(&low[frame.at * 40..]);
    }
    Ok(frames)
}

pub(super) fn analyze(pcm: &[f32], rate: usize, config: Config) -> Result<Vec<Frame>, SpeechError> {
    let frames = features(pcm, rate)?;
    if frames.is_empty() {
        return Err(SpeechError::Silence);
    }
    let mut levels: Vec<_> = frames.iter().map(|f| f.energy).collect();
    levels.sort_unstable_by(f32::total_cmp);
    let noise = levels[levels.len() / 10];
    // A short line in a long capture may occupy less than 5% of the file.
    let loud = levels[levels.len() * 95 / 100].max(levels[levels.len() - 1] - 12.);
    let gate = (noise + 9.)
        .clamp(loud - 38., loud - 16.)
        .max(config.floor_db);
    let mut active: Vec<_> = frames.iter().map(|f| f.energy >= gate).collect();
    // Reject isolated transients before closing gaps. Preserve short
    // stops within words and remove long stretches of background.
    for range in active.chunk_by_mut(|a, b| a == b) {
        if range.len() < 3 {
            range.fill(false);
        }
    }
    let first = active.iter().position(|a| *a).ok_or(SpeechError::Silence)?;
    let last = active
        .iter()
        .rposition(|a| *a)
        .ok_or(SpeechError::Silence)?;
    let threshold = config.pause.as_nanos().div_ceil(10_000_000) as usize;
    for gap in active[first..=last].chunk_by_mut(|a, b| a == b) {
        if gap.len() < threshold {
            gap.fill(true);
        }
    }
    let mut speech = Vec::with_capacity(last + 1 - first);
    for (mut frame, retain) in frames.into_iter().zip(active) {
        if retain {
            frame.energy = ((frame.energy - gate + 3.) / (loud - gate + 3.).max(3.)).clamp(0., 1.);
            speech.push(frame);
        }
    }
    Ok(speech)
}

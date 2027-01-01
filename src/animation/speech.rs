//! Estimate mouth timing from a mono recording and a matching English transcript.
//!
//! This is a deterministic acoustic heuristic for one speaker. It follows
//! the supplied words in order. It cannot recognize or verify the words.
//! Review low-scoring boundaries before final delivery.
//!
//! ```
//! use ironshot::animation::{speech, viseme::VisemeTrack};
//! fn lip_sync(pcm: &[f32], rate: u32, text: &str)
//!     -> Result<VisemeTrack, Box<dyn std::error::Error>>
//! {
//!     let alignment = speech::align(pcm, rate, text, Default::default())?;
//!     Ok(alignment.visemes(Default::default())?)
//! }
//! ```

mod analysis;
mod fit;

use super::viseme::{
    Options, TimedViseme, TimedWord, Viseme, VisemeError, VisemeTrack, word_visemes,
};
use std::{ops::Range, time::Duration};

/// Detection parameters for a single dialogue take.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Quietest acceptable 10 ms RMS level, in dBFS. Adaptive detection
    /// can increase this threshold in the presence of background noise.
    pub floor_db: f32,
    /// Excise quiet intervals at least this long from the timing model.
    /// Rounded up to the next 10 ms analysis boundary.
    pub pause: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            floor_db: -65.,
            pause: Duration::from_millis(180),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpeechError {
    #[error("expected mono audio at 8000..192000 Hz with finite samples")]
    Audio,
    #[error("expected floor_db in -120..0 and pause in 50..2000 ms")]
    Config,
    #[error("no detectable speech above the noise floor")]
    Silence,
    #[error("expected a transcript with pronounceable words")]
    Transcript,
    #[error(
        "expected at most 180 seconds and 1024 words, with at most 128 bytes and 128 shapes per word"
    )]
    Capacity,
    #[error("not enough speech for the transcript")]
    TooShort,
}

/// Timing prior to visual anticipation. Confidence is a heuristic fit
/// score in 0..1. It measures acoustic support for the timing.
#[derive(Clone, Copy, Debug)]
pub struct AlignedWord<'a> {
    pub word: TimedWord<'a>,
    pub confidence: f32,
}

#[derive(Debug, Clone)]
pub struct Alignment<'a> {
    /// Full recording duration, including leading and trailing silence.
    pub duration: Duration,
    pub words: Vec<AlignedWord<'a>>,
    /// Silent intervals, including trimmed leading and trailing silence.
    pub pauses: Vec<Range<Duration>>,
    /// Mean of the individual word scores.
    pub confidence: f32,
    cues: Vec<TimedViseme>,
    pause: Duration,
}

impl<'a> Alignment<'a> {
    /// Spoken word at recording time, before any visual anticipation.
    /// Suitable for highlighting a caption. Silence returns `None`.
    #[must_use]
    pub fn word_at(&self, time: Duration) -> Option<AlignedWord<'a>> {
        let pause = self.pauses.partition_point(|p| p.end <= time);
        if self.pauses.get(pause).is_some_and(|p| p.contains(&time)) {
            return None;
        }
        let i = self.words.partition_point(|entry| entry.word.end <= time);
        self.words
            .get(i)
            .copied()
            .filter(|entry| entry.word.start <= time)
    }

    /// Acoustically adjusted intervals before lead, blink and blending.
    #[must_use]
    pub fn cues(&self) -> &[TimedViseme] {
        &self.cues
    }

    /// Convert to the seekable track used by morph and joint rigs.
    /// Cap the pause setting so every detected gap allows the lips to rest.
    pub fn visemes(&self, mut options: Options) -> Result<VisemeTrack, VisemeError> {
        options.pause = options.pause.min(self.pause);
        VisemeTrack::new(self.cues.iter().copied(), options)
    }
}

struct Token<'a> {
    text: &'a str,
    shapes: Vec<Viseme>,
}

fn transcript(
    text: &str,
    mut pronounce: impl FnMut(&str) -> Vec<Viseme>,
) -> Result<Vec<Token<'_>>, SpeechError> {
    let mut words = Vec::new();
    for token in text.split_whitespace() {
        if token.len() > 128 {
            return Err(SpeechError::Capacity);
        }
        let shapes = pronounce(token);
        if shapes.is_empty() {
            if token.chars().any(char::is_alphanumeric) {
                return Err(SpeechError::Transcript);
            }
            continue;
        }
        if words.len() == 1024 || shapes.len() > 128 {
            return Err(SpeechError::Capacity);
        }
        words.push(Token {
            text: token,
            shapes,
        });
    }
    if words.is_empty() {
        return Err(SpeechError::Transcript);
    }
    Ok(words)
}

fn time(index: usize) -> Duration {
    Duration::from_millis(index as u64 * 10)
}

/// Fit English spelling to one mono f32 recording, where 1.0 means full
/// scale. Audio and text must describe the same take. Pass spoken numbers
/// as words. Up to 180 seconds of 8..192 kHz audio per call.
///
/// Adaptive activity detection removes long quiet regions. Two monotonic
/// dynamic programs choose word and then mouth boundaries from energy
/// valleys, spectral changes, vocal periodicity and duration priors.
pub fn align<'a>(
    mono: &[f32],
    rate: u32,
    text: &'a str,
    config: Config,
) -> Result<Alignment<'a>, SpeechError> {
    align_with(mono, rate, text, config, word_visemes)
}

/// Supply pronunciations for names, technical terms or another language.
/// The callback receives each whitespace-delimited token with punctuation
/// intact. Return a nonempty mouth sequence for each spoken word. Return
/// an empty vector for punctuation-only tokens.
pub fn align_with<'a>(
    mono: &[f32],
    rate: u32,
    text: &'a str,
    config: Config,
    pronounce: impl FnMut(&str) -> Vec<Viseme>,
) -> Result<Alignment<'a>, SpeechError> {
    if !(8_000..=192_000).contains(&rate) {
        return Err(SpeechError::Audio);
    }
    if mono.len() > 180 * rate as usize {
        return Err(SpeechError::Capacity);
    }
    if !(-120.0..=0.).contains(&config.floor_db)
        || !(Duration::from_millis(50)..=Duration::from_secs(2)).contains(&config.pause)
    {
        return Err(SpeechError::Config);
    }
    let tokens = transcript(text, pronounce)?;
    let duration = Duration::from_secs_f64(mono.len() as f64 / f64::from(rate));
    let frames = analysis::analyze(mono, rate as usize, config)?;
    let mut pauses = Vec::new();
    let mut cursor = Duration::ZERO;
    for frame in &frames {
        let start = time(frame.at);
        if cursor < start {
            pauses.push(cursor..start);
        }
        cursor = time(frame.at + 1).min(duration);
    }
    if cursor < duration {
        pauses.push(cursor..duration);
    }
    let cuts = fit::words(&tokens, &frames)?;
    let mut words = Vec::with_capacity(tokens.len());
    let mut cues = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let range = cuts[i]..cuts[i + 1];
        let audio = &frames[range.clone()];
        let start = time(audio[0].at);
        let end = time(audio[audio.len() - 1].at + 1).min(duration);
        let confidence = fit::confidence(&frames, range, token);
        words.push(AlignedWord {
            word: TimedWord {
                text: token.text,
                start,
                end,
            },
            confidence,
        });
        // A short closure must survive even at stop-motion frame rates.
        let shapes =
            if end - start <= Duration::from_millis(85) && token.shapes.contains(&Viseme::Mm) {
                &[Viseme::Mm][..]
            } else {
                &token.shapes
            };
        let boundaries = fit::shapes(shapes, audio)?;
        for (&viseme, pair) in shapes.iter().zip(boundaries.windows(2)) {
            // A long gap can occur even within a word. Never stretch one
            // vowel across silence to accommodate a mismatched transcript.
            for group in audio[pair[0]..pair[1]].chunk_by(|a, b| b.at == a.at + 1) {
                cues.push(TimedViseme {
                    viseme,
                    start: time(group[0].at),
                    end: time(group[group.len() - 1].at + 1).min(duration),
                });
            }
        }
    }
    let confidence = words.iter().map(|w| w.confidence).sum::<f32>() / words.len() as f32;
    Ok(Alignment {
        duration,
        words,
        pauses,
        confidence,
        cues,
        pause: config.pause,
    })
}

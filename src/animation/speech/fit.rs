//! Segmental dynamic programming on the activity-compressed timeline.
//! Each state chooses a contiguous, nonempty interval. Only predecessor
//! indices inside the search band are kept for backtracking.

use super::{SpeechError, Token, Viseme, analysis::Frame};
use std::ops::Range;

fn open(v: Viseme) -> bool {
    matches!(
        v,
        Viseme::Ee | Viseme::Eh | Viseme::Ah | Viseme::Oh | Viseme::Ooh
    )
}

fn weight(v: Viseme) -> f32 {
    if open(v) { 2.2 } else { 1. }
}

fn units(token: &Token<'_>) -> f32 {
    1.5 + token.shapes.iter().copied().map(weight).sum::<f32>()
}

fn boundary(frames: &[Frame], i: usize) -> f32 {
    if i == 0 || i == frames.len() || frames[i].at != frames[i - 1].at + 1 {
        return 1.;
    }
    let left = frames[i - 1];
    let right = frames[i];
    let trough = 1. - left.energy.min(right.energy);
    let change = (left.bright - right.bright).abs()
        + (left.energy - right.energy).abs()
        + 0.65 * (left.voiced - right.voiced).abs();
    (0.68 * trough + 0.55 * change).min(1.)
}

pub(super) fn confidence(frames: &[Frame], range: Range<usize>, token: &Token<'_>) -> f32 {
    let edges = 0.5 * (boundary(frames, range.start) + boundary(frames, range.end));
    let speech = &frames[range];
    let n = speech.len() as f32;
    let pace = (n / (5. * units(token))).ln().abs();
    let quality = speech
        .iter()
        .map(|f| f.energy * (0.4 + 0.6 * f.voiced))
        .sum::<f32>()
        / n;
    let breaks = speech.windows(2).filter(|p| p[1].at != p[0].at + 1).count();
    let fit = (0.46 * edges + 0.54 * quality) / (1. + 0.45 * pace * pace);
    (fit / (1. + breaks as f32)).clamp(0., 1.)
}

struct State {
    weight: f32,
    min: usize,
    punctuated: bool,
    viseme: Option<Viseme>,
}

pub(super) fn words(tokens: &[Token<'_>], frames: &[Frame]) -> Result<Vec<usize>, SpeechError> {
    let states = tokens
        .iter()
        .map(|token| State {
            weight: units(token),
            min: token.shapes.len().max(5),
            punctuated: token.text.contains([',', '.', ';', '?', '!', ':']),
            viseme: None,
        })
        .collect::<Vec<_>>();
    partition(&states, frames)
}

pub(super) fn shapes(shapes: &[Viseme], frames: &[Frame]) -> Result<Vec<usize>, SpeechError> {
    let states = shapes
        .iter()
        .map(|&v| State {
            weight: weight(v),
            min: 1,
            punctuated: false,
            viseme: Some(v),
        })
        .collect::<Vec<_>>();
    partition(&states, frames)
}

// Vowels favor loud periodic sections. Stops and bilabials favor
// closures. Fricatives favor bright, less periodic regions. These are
// broad classes, with no acoustic claim about exact pronunciation.
fn mismatch(v: Viseme, f: Frame) -> f32 {
    match v {
        Viseme::Mm => 0.8 * f.energy + 0.2 * f.bright,
        Viseme::Fv | Viseme::Ch | Viseme::Th => 0.45 * f.voiced + 0.55 * (1. - f.bright),
        Viseme::Dd => 0.45 * f.energy + 0.2 * f.voiced,
        _ => 1. - f.energy * (0.4 + 0.6 * f.voiced),
    }
}

struct Row {
    begin: usize,
    parents: Vec<u16>,
}

fn partition(states: &[State], frames: &[Frame]) -> Result<Vec<usize>, SpeechError> {
    let n = frames.len();
    let required = states.iter().map(|s| s.min).sum::<usize>();
    if required > n {
        return Err(SpeechError::TooShort);
    }
    if states.len() == 1 {
        return Ok(vec![0, n]);
    }

    let total: f32 = states.iter().map(|s| s.weight).sum();
    let slack = (n - required) as f32 / total;
    let radius = if states[0].viseme.is_some() {
        30
    } else {
        (n / 8).clamp(60, 220)
    };
    let edges: Vec<_> = (0..=n).map(|i| boundary(frames, i)).collect();
    let mut gaps = vec![0; n + 1];
    for i in 1..n {
        gaps[i] = gaps[i - 1] + usize::from(frames[i].at != frames[i - 1].at + 1);
    }
    gaps[n] = gaps[n - 1];
    let mut path = Vec::with_capacity(states.len());
    let mut previous = vec![0.];
    let mut first = 0;
    let mut expected = 0.;
    let mut minimum = 0;
    let mut prefix = vec![0.; n + 1];
    for (k, state) in states.iter().enumerate() {
        let target = state.min as f32 + slack * state.weight;
        expected += target;
        minimum += state.min;
        let center = expected.round() as usize;
        let (begin, end) = if k + 1 == states.len() {
            (n, n)
        } else {
            (
                minimum.max(center.saturating_sub(radius)),
                (center + radius).min(n - (required - minimum)),
            )
        };
        let mut next = vec![f32::INFINITY; end - begin + 1];
        let mut parents = vec![0_u16; next.len()];
        if let Some(shape) = state.viseme {
            for i in first..end {
                prefix[i + 1] = prefix[i] + mismatch(shape, frames[i]);
            }
        }
        // Duration costs only depend on interval length. Evaluate the log
        // once per possible duration, outside the predecessor search.
        let max_len = (target * 3. + 45.).ceil() as usize;
        let costs = (0..=max_len.min(end - first))
            .map(|len| {
                let ratio = len.max(1) as f32 / target;
                ratio.ln().powi(2) * if state.viseme.is_some() { 1.4 } else { 3.1 }
            })
            .collect::<Vec<_>>();
        for stop in begin..=end {
            let mut reward = edges[stop];
            if state.viseme.is_none() && stop < n {
                if gaps[stop] > gaps[stop - 1] {
                    reward += if state.punctuated { 5. } else { 3. };
                } else if state.punctuated {
                    reward += edges[stop];
                }
            }
            let lo = stop.saturating_sub(max_len).max(first);
            let hi = (stop - state.min).min(first + previous.len() - 1);
            for start in lo..=hi {
                let len = stop - start;
                let mut cost = previous[start - first] + costs[len] - reward;
                if state.viseme.is_some() {
                    cost += 0.55 * (prefix[stop] - prefix[start]);
                } else {
                    cost += 2. * (gaps[stop - 1] - gaps[start]) as f32;
                }
                if cost < next[stop - begin] {
                    next[stop - begin] = cost;
                    // The maximum take length is 18,000 analysis frames.
                    parents[stop - begin] = start as u16;
                }
            }
        }
        path.push(Row { begin, parents });
        previous = next;
        first = begin;
    }
    if !previous[0].is_finite() {
        return Err(SpeechError::TooShort);
    }
    let mut cuts = vec![n; states.len() + 1];
    for (i, row) in path.into_iter().enumerate().rev() {
        cuts[i] = usize::from(row.parents[cuts[i + 1] - row.begin]);
    }
    Ok(cuts)
}

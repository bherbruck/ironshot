use super::{MixError, amplitude};
use crate::master::RATE;

/// Linked peak compressor with a soft knee and smoothed gain reduction.
/// Set attack to zero for immediate gain changes. This is a sample peak
/// processor, not a replacement for true-peak mastering.
#[derive(Debug, Clone, Copy)]
pub struct Compressor {
    /// Use another bus's stereo output for detection, or the insert input.
    pub sidechain: Option<usize>,
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
}

impl Default for Compressor {
    fn default() -> Self {
        Self {
            sidechain: None,
            threshold_db: -18.,
            ratio: 4.,
            knee_db: 6.,
            attack_ms: 5.,
            release_ms: 120.,
            makeup_db: 0.,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Effect {
    Compressor(Compressor),
    /// One-pole DC and rumble removal.
    HighPass {
        hz: f32,
    },
    /// Stereo echo. Ping-pong swaps channels in the feedback path.
    Delay {
        time_ms: f32,
        feedback: f32,
        ping_pong: bool,
        wet: f32,
    },
    /// Eight-line feedback delay network. Decay is low-frequency time to
    /// -60 dB. Damping in 0..0.99 controls high-frequency absorption.
    Reverb {
        decay_s: f32,
        damping: f32,
        wet: f32,
    },
}

pub(super) enum Processor {
    Compressor {
        cfg: Compressor,
        attack: f32,
        release: f32,
        reduction: f32,
    },
    HighPass {
        pole: f32,
        low: [f32; 2],
    },
    Delay {
        line: Line<[f32; 2]>,
        feedback: f32,
        ping_pong: bool,
        wet: f32,
    },
    Reverb(Box<Room>),
}

fn smoothing(ms: f32) -> f32 {
    if ms == 0. {
        1.
    } else {
        -(-1000. / (ms * RATE as f32)).exp_m1()
    }
}

impl Processor {
    pub(super) fn new(effect: Effect, budget: &mut usize) -> Result<Self, MixError> {
        match effect {
            Effect::Compressor(cfg) => {
                if !(-120.0..=12.).contains(&cfg.threshold_db)
                    || !(1.0..=100.).contains(&cfg.ratio)
                    || !(0.0..=60.).contains(&cfg.knee_db)
                    || !(0.0..=5_000.).contains(&cfg.attack_ms)
                    || !(0.0..=10_000.).contains(&cfg.release_ms)
                    || !(-120.0..=36.).contains(&cfg.makeup_db)
                {
                    return Err(MixError::Effect("compressor"));
                }
                Ok(Self::Compressor {
                    cfg,
                    attack: smoothing(cfg.attack_ms),
                    release: smoothing(cfg.release_ms),
                    reduction: 0.,
                })
            }
            Effect::HighPass { hz } => {
                if !(1.0..=20_000.).contains(&hz) {
                    return Err(MixError::Effect("high-pass"));
                }
                Ok(Self::HighPass {
                    pole: (-std::f32::consts::TAU * hz / RATE as f32).exp(),
                    low: [0.; 2],
                })
            }
            Effect::Delay {
                time_ms,
                feedback,
                ping_pong,
                wet,
            } => {
                if !(0.1..=5_000.).contains(&time_ms)
                    || !(0.0..=0.99).contains(&feedback)
                    || !(0.0..=1.).contains(&wet)
                {
                    return Err(MixError::Effect("delay"));
                }
                let n = (time_ms * (RATE / 1000) as f32).round() as usize;
                reserve(budget, n)?;
                Ok(Self::Delay {
                    line: Line::new(n),
                    feedback,
                    ping_pong,
                    wet,
                })
            }
            Effect::Reverb {
                decay_s,
                damping,
                wet,
            } => {
                if !(0.05..=30.).contains(&decay_s)
                    || !(0.0..=0.99).contains(&damping)
                    || !(0.0..=1.).contains(&wet)
                {
                    return Err(MixError::Effect("reverb"));
                }
                reserve(budget, LENGTHS.iter().sum::<usize>().div_ceil(2))?;
                Ok(Self::Reverb(Box::new(Room::new(decay_s, damping, wet))))
            }
        }
    }

    pub(super) fn apply(&mut self, mut signal: [f32; 2], buses: &[[f32; 2]]) -> [f32; 2] {
        match self {
            Self::Compressor {
                cfg,
                attack,
                release,
                reduction,
            } => {
                let [l, r] = cfg.sidechain.map_or(signal, |key| buses[key]);
                let level = 20. * l.abs().max(r.abs()).max(1e-10).log10();
                let over = level - cfg.threshold_db;
                let half = 0.5 * cfg.knee_db;
                let excess = if over <= -half {
                    0.
                } else if over >= half {
                    over
                } else {
                    (over + half).powi(2) / (2. * cfg.knee_db)
                };
                let target = excess * (1. - cfg.ratio.recip());
                *reduction += (target - *reduction)
                    * if target > *reduction {
                        *attack
                    } else {
                        *release
                    };
                let gain = amplitude(cfg.makeup_db - *reduction);
                signal.map(|x| x * gain)
            }
            Self::HighPass { pole, low } => {
                for (x, dc) in signal.iter_mut().zip(low) {
                    *dc += (1. - *pole) * (*x - *dc);
                    *x -= *dc;
                }
                signal
            }
            Self::Delay {
                line,
                feedback,
                ping_pong,
                wet,
            } => {
                let echo = line.peek();
                let tap = if *ping_pong { [echo[1], echo[0]] } else { echo };
                line.write(std::array::from_fn(|i| signal[i] + *feedback * tap[i]));
                blend(signal, echo, *wet)
            }
            Self::Reverb(room) => room.process(signal),
        }
    }
}

fn reserve(budget: &mut usize, frames: usize) -> Result<(), MixError> {
    *budget = budget.checked_sub(frames).ok_or(MixError::Capacity)?;
    Ok(())
}

fn blend(dry: [f32; 2], echo: [f32; 2], wet: f32) -> [f32; 2] {
    std::array::from_fn(|i| dry[i] * (1. - wet) + echo[i] * wet)
}

pub(super) struct Line<T> {
    samples: Vec<T>,
    head: usize,
}

impl<T: Copy + Default> Line<T> {
    fn new(length: usize) -> Self {
        Self {
            samples: vec![T::default(); length],
            head: 0,
        }
    }
    fn peek(&self) -> T {
        self.samples[self.head]
    }
    fn write(&mut self, x: T) {
        self.samples[self.head] = x;
        self.head += 1;
        if self.head == self.samples.len() {
            self.head = 0;
        }
    }
}

const LENGTHS: [usize; 8] = [853, 997, 1151, 1327, 1487, 1657, 1871, 2081];

pub(super) struct Room {
    lines: [Line<f32>; 8],
    gains: [f32; 8],
    low: [f32; 8],
    damping: f32,
    wet: f32,
}

impl Room {
    fn new(decay: f32, damping: f32, wet: f32) -> Self {
        Self {
            lines: LENGTHS.map(Line::new),
            gains: LENGTHS.map(|n| amplitude(-60. * n as f32 / (decay * RATE as f32))),
            low: [0.; 8],
            damping,
            wet,
        }
    }

    fn process(&mut self, signal: [f32; 2]) -> [f32; 2] {
        let mut echo = [0.; 2];
        let mut taps = [0.; 8];
        for (i, tap) in taps.iter_mut().enumerate() {
            let delayed = self.lines[i].peek();
            echo[i % 2] += delayed * if i & 2 == 0 { 0.5 } else { -0.5 };
            self.low[i] += (1. - self.damping) * (delayed - self.low[i]);
            *tap = self.low[i] * self.gains[i];
        }
        // Householder reflection I - 2vvᵀ/(vᵀv), with v = [1; 8].
        // The orthogonal feedback matrix preserves energy before damping.
        let reflection = 0.25 * taps.iter().sum::<f32>();
        for (i, tap) in taps.into_iter().enumerate() {
            self.lines[i].write(0.5 * signal[i % 2] + tap - reflection);
        }
        blend(signal, echo, self.wet)
    }
}

//! Streaming stereo bus graph for 48 kHz PCM. Feed one frame per bus per call.
//! Process in chronological order, including silence between clips and any
//! desired tail. Frame numbers in automation are absolute PCM sample indices.
//!
//! ```
//! use ironshot::master::mix::{Bus, Router, Effect, Compressor};
//! let master = Bus {
//!     effects: vec![Effect::Compressor(Compressor::default())],
//!     ..Bus::default()
//! };
//! let voice = Bus { output: Some(0), ..Bus::default() };
//! let mut mix = Router::new(vec![master, voice], 0)?;
//! let stereo = mix.process(&[[0.; 2], [0.; 2]])?;
//! assert_eq!(stereo, [0.; 2]);
//! # Ok::<(), ironshot::master::mix::MixError>(())
//! ```

mod effects;
#[cfg(test)]
mod tests;

use effects::Processor;
pub use effects::{Compressor, Effect};
use thiserror::Error;

#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
pub enum MixError {
    #[error("expected 1..64 buses with a valid master index")]
    Layout,
    #[error("invalid routing at bus {0} (check bus indices, sends and master output)")]
    Route(usize),
    #[error("bus routing contains a cycle through an output, send or sidechain")]
    Cycle,
    #[error("automation requires finite values and strictly increasing sample positions")]
    Keys,
    #[error("expected gain in -120..36 dB and balance in -1..1")]
    Fader,
    #[error("invalid {0} settings")]
    Effect(&'static str),
    #[error("mix exceeds 8 effects per bus or 5 million stereo delay frames")]
    Capacity,
    #[error("expected one finite stereo input per bus")]
    Input,
    #[error("nonfinite audio at bus {0}")]
    Overflow(usize),
}

/// Interpolation in the specified control's units, including dB for gain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Curve {
    Hold,
    #[default]
    Linear,
    Smooth,
}

/// One scalar control. Before the first and after the last key the end
/// values are held. The default is a constant zero.
#[derive(Debug, Clone, Default)]
pub struct Automation {
    first: f32,
    keys: Vec<(u64, f32)>,
    curve: Curve,
}

impl Automation {
    pub fn constant(value: f32) -> Result<Self, MixError> {
        if !value.is_finite() {
            return Err(MixError::Keys);
        }
        Ok(Self {
            first: value,
            ..Self::default()
        })
    }

    pub fn new(keys: Vec<(u64, f32)>, curve: Curve) -> Result<Self, MixError> {
        if keys.is_empty()
            || keys.windows(2).any(|p| p[0].0 >= p[1].0)
            || keys.iter().any(|(_, value)| !value.is_finite())
        {
            return Err(MixError::Keys);
        }
        Ok(Self {
            first: keys[0].1,
            keys,
            curve,
        })
    }

    #[must_use]
    pub fn value(&self, at: u64) -> f32 {
        if self.keys.is_empty() || at < self.keys[0].0 {
            return self.first;
        }
        let i = self.keys.partition_point(|&(s, _)| s <= at);
        let (start, a) = self.keys[i - 1];
        let Some(&(end, b)) = self.keys.get(i) else {
            return a;
        };
        let t = (at - start) as f64 / (end - start) as f64;
        let u = match self.curve {
            Curve::Hold => return a,
            Curve::Linear => t,
            Curve::Smooth => t * t * (3. - 2. * t),
        };
        (f64::from(a) * (1. - u) + f64::from(b) * u) as f32
    }

    fn check(&self, range: std::ops::RangeInclusive<f32>) -> Result<(), MixError> {
        if range.contains(&self.first) && self.keys.iter().all(|(_, v)| range.contains(v)) {
            Ok(())
        } else {
            Err(MixError::Fader)
        }
    }
}

fn amplitude(db: f32) -> f32 {
    10_f32.powf(db / 20.)
}

#[derive(Debug, Clone)]
enum Gain {
    Static(f32),
    Varying(Automation),
}

impl Gain {
    fn new(control: Automation) -> Result<Self, MixError> {
        control.check(-120.0..=36.)?;
        Ok(if control.keys.len() <= 1 {
            Self::Static(amplitude(control.first))
        } else {
            Self::Varying(control)
        })
    }

    fn at(&self, index: u64) -> f32 {
        match self {
            Self::Static(gain) => *gain,
            Self::Varying(control) => amplitude(control.value(index)),
        }
    }
}

/// Stereo balance attenuates only the opposite channel, retaining the
/// original channel separation. Gain precedes balance.
#[derive(Debug, Clone)]
pub struct Fader {
    gain: Gain,
    pan: Automation,
}

impl Fader {
    pub fn new(gain_db: Automation, pan: Automation) -> Result<Self, MixError> {
        pan.check(-1.0..=1.)?;
        Ok(Self {
            gain: Gain::new(gain_db)?,
            pan,
        })
    }

    #[must_use]
    pub fn apply(&self, at: u64, [l, r]: [f32; 2]) -> [f32; 2] {
        let gain = self.gain.at(at);
        let pan = self.pan.value(at);
        [l * gain * (1. - pan.max(0.)), r * gain * (1. + pan.min(0.))]
    }
}

/// Additional parallel route. Sends always tap the output of the inserts.
#[derive(Clone, Debug)]
pub struct Send {
    pub bus: usize,
    pub gain_db: Automation,
    pub pre_fader: bool,
}

/// Inputs are summed with incoming routes, then processed by inserts in
/// order, followed by the fader. A bus with no output is a key or send-only
/// bus unless designated as master.
#[derive(Clone, Debug, Default)]
pub struct Bus {
    pub output: Option<usize>,
    pub gain_db: Automation,
    pub pan: Automation,
    pub sends: Vec<Send>,
    pub effects: Vec<Effect>,
}

struct Channel {
    fader: Fader,
    output: Option<usize>,
    sends: Vec<(usize, Gain, bool)>,
    effects: Vec<Processor>,
}

/// Stateful routing compiled once in dependency order. No allocations
/// occur while processing samples. Build a fresh router to restart a mix.
pub struct Router {
    channels: Vec<Channel>,
    master: usize,
    order: Vec<usize>,
    buffers: Vec<[f32; 2]>,
    at: u64,
}

impl Router {
    /// Effects with a sidechain read the other bus after all its inserts
    /// and fader. This dependency also participates in cycle detection.
    pub fn new(buses: Vec<Bus>, master: usize) -> Result<Self, MixError> {
        Self::new_at(buses, master, 0)
    }

    /// Start automation at an absolute sample index with empty effect
    /// buffers. Use this to skip leading silence or seek in an insert-free
    /// graph. To retain active tails, process from the first audible input.
    pub fn new_at(buses: Vec<Bus>, master: usize, at: u64) -> Result<Self, MixError> {
        let n = buses.len();
        if n > 64 || master >= n {
            return Err(MixError::Layout);
        }
        let mut deps = vec![0_u64; n];
        for (i, bus) in buses.iter().enumerate() {
            if bus.effects.len() > 8 {
                return Err(MixError::Capacity);
            }
            if bus.sends.len() > 64 || (i == master && bus.output.is_some()) {
                return Err(MixError::Route(i));
            }
            for dst in bus
                .output
                .into_iter()
                .chain(bus.sends.iter().map(|s| s.bus))
            {
                *deps.get_mut(dst).ok_or(MixError::Route(i))? |= 1 << i;
            }
            for effect in &bus.effects {
                if let Effect::Compressor(Compressor {
                    sidechain: Some(key),
                    ..
                }) = *effect
                {
                    if key >= n {
                        return Err(MixError::Route(i));
                    }
                    deps[i] |= 1 << key;
                }
            }
        }
        let mut order = Vec::with_capacity(n);
        let mut ready = 0_u64;
        while order.len() < n {
            let i = deps
                .iter()
                .enumerate()
                .position(|(i, mask)| ready & (1 << i) == 0 && mask & !ready == 0)
                .ok_or(MixError::Cycle)?;
            order.push(i);
            ready |= 1 << i;
        }
        let mut budget = 5_000_000;
        let mut channels = Vec::with_capacity(n);
        for bus in buses {
            let mut sends = Vec::with_capacity(bus.sends.len());
            for send in bus.sends {
                sends.push((send.bus, Gain::new(send.gain_db)?, send.pre_fader));
            }
            channels.push(Channel {
                fader: Fader::new(bus.gain_db, bus.pan)?,
                output: bus.output,
                sends,
                effects: bus
                    .effects
                    .into_iter()
                    .map(|fx| Processor::new(fx, &mut budget))
                    .collect::<Result<_, _>>()?,
            });
        }
        Ok(Self {
            channels,
            master,
            order,
            buffers: vec![[0.; 2]; n],
            at,
        })
    }

    /// Feed one stereo frame per bus, including zeroes for buses receiving
    /// only routed audio. The result is the master's post-fader output.
    pub fn process(&mut self, inputs: &[[f32; 2]]) -> Result<[f32; 2], MixError> {
        if inputs.len() != self.channels.len() || !inputs.iter().flatten().all(|x| x.is_finite()) {
            return Err(MixError::Input);
        }
        self.buffers.copy_from_slice(inputs);
        for &i in &self.order {
            let channel = &mut self.channels[i];
            let mut dry = self.buffers[i];
            for effect in &mut channel.effects {
                dry = effect.apply(dry, &self.buffers);
            }
            let post = channel.fader.apply(self.at, dry);
            if !(post[0].is_finite() && post[1].is_finite()) {
                return Err(MixError::Overflow(i));
            }
            self.buffers[i] = post;
            if let Some(dst) = channel.output {
                add(&mut self.buffers[dst], post, 1.);
            }
            for (dst, gain, pre) in &channel.sends {
                add(
                    &mut self.buffers[*dst],
                    if *pre { dry } else { post },
                    gain.at(self.at),
                );
            }
        }
        self.at = self.at.saturating_add(1);
        Ok(self.buffers[self.master])
    }

    /// Most recent stereo output per bus, after inserts and automation.
    #[must_use]
    pub fn outputs(&self) -> &[[f32; 2]] {
        &self.buffers
    }
}

fn add(out: &mut [f32; 2], input: [f32; 2], gain: f32) {
    out[0] += input[0] * gain;
    out[1] += input[1] * gain;
}

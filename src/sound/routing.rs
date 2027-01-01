//! Strict JSON front end for the native bus graph.
#[cfg(test)]
mod tests;

use super::*;
use ironshot::master::mix::{Automation, Bus, Compressor, Curve, Effect, Fader, Router, Send};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mix {
    #[serde(default)]
    buses: Vec<BusSpec>,
    #[serde(default)]
    routes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BusSpec {
    name: String,
    output: Option<String>,
    #[serde(default)]
    send_only: bool,
    #[serde(default)]
    gain_db: Control,
    #[serde(default)]
    pan: Control,
    #[serde(default)]
    sends: Vec<SendSpec>,
    #[serde(default)]
    effects: Vec<Insert>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SendSpec {
    bus: String,
    #[serde(default)]
    gain_db: Control,
    #[serde(default)]
    pre_fader: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shape {
    Hold,
    Linear,
    Smooth,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Control {
    Value(f32),
    Keys(Vec<(u32, f32)>),
    Curve { keys: Vec<(u32, f32)>, curve: Shape },
}

impl Default for Control {
    fn default() -> Self {
        Self::Value(0.)
    }
}

fn automate(
    keys: &[(u32, f32)],
    origin: u32,
    span: u32,
    fps: FrameRate,
    curve: Curve,
) -> Result<Automation> {
    ensure!(
        keys.len() <= 65_536,
        "expected at most 65536 automation keys"
    );
    ensure!(
        keys.iter().all(|(at, _)| *at <= span),
        "automation frame out of range"
    );
    let points = keys
        .iter()
        .map(|&(at, v)| (boundary(origin + at, fps), v))
        .collect();
    Ok(Automation::new(points, curve)?)
}

impl Control {
    fn compile(&self, fps: FrameRate) -> Result<Automation> {
        let (keys, shape) = match self {
            Self::Value(v) => return Ok(Automation::constant(*v)?),
            Self::Keys(keys) => (keys, Curve::Linear),
            Self::Curve { keys, curve } => (
                keys,
                match curve {
                    Shape::Hold => Curve::Hold,
                    Shape::Linear => Curve::Linear,
                    Shape::Smooth => Curve::Smooth,
                },
            ),
        };
        automate(keys, 0, u32::MAX, fps, shape)
    }
}

pub(super) fn strip_fader(strip: &Strip, fps: FrameRate) -> Result<Fader> {
    let local = |keys: &[(u32, f32)]| {
        if keys.is_empty() {
            Ok(Automation::default())
        } else {
            automate(
                keys,
                strip.start,
                strip.end - strip.start,
                fps,
                Curve::Linear,
            )
        }
    };
    Ok(Fader::new(
        local(&strip.gain_keys)?,
        local(&strip.pan_keys)?,
    )?)
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Insert {
    Compressor {
        sidechain: Option<String>,
        threshold_db: Option<f32>,
        ratio: Option<f32>,
        knee_db: Option<f32>,
        attack_ms: Option<f32>,
        release_ms: Option<f32>,
        makeup_db: Option<f32>,
    },
    HighPass {
        hz: f32,
    },
    Delay {
        time_ms: f32,
        feedback: Option<f32>,
        #[serde(default)]
        ping_pong: bool,
        wet: Option<f32>,
    },
    Reverb {
        decay_s: Option<f32>,
        damping: Option<f32>,
        wet: Option<f32>,
    },
}

type Ids = HashMap<String, usize>;

fn lookup(ids: &Ids, name: &str) -> Result<usize> {
    ids.get(name)
        .copied()
        .with_context(|| format!("unknown audio bus {name:?}"))
}

impl Insert {
    fn compile(&self, ids: &Ids) -> Result<Effect> {
        Ok(match *self {
            Self::Compressor {
                ref sidechain,
                threshold_db,
                ratio,
                knee_db,
                attack_ms,
                release_ms,
                makeup_db,
            } => {
                let cfg = Compressor::default();
                Effect::Compressor(Compressor {
                    sidechain: sidechain
                        .as_deref()
                        .map(|name| lookup(ids, name))
                        .transpose()?,
                    threshold_db: threshold_db.unwrap_or(cfg.threshold_db),
                    ratio: ratio.unwrap_or(cfg.ratio),
                    knee_db: knee_db.unwrap_or(cfg.knee_db),
                    attack_ms: attack_ms.unwrap_or(cfg.attack_ms),
                    release_ms: release_ms.unwrap_or(cfg.release_ms),
                    makeup_db: makeup_db.unwrap_or(cfg.makeup_db),
                })
            }
            Self::HighPass { hz } => Effect::HighPass { hz },
            Self::Delay {
                time_ms,
                feedback,
                ping_pong,
                wet,
            } => Effect::Delay {
                time_ms,
                feedback: feedback.unwrap_or(0.25),
                ping_pong,
                wet: wet.unwrap_or(1.),
            },
            Self::Reverb {
                decay_s,
                damping,
                wet,
            } => Effect::Reverb {
                decay_s: decay_s.unwrap_or(1.4),
                damping: damping.unwrap_or(0.35),
                wet: wet.unwrap_or(1.),
            },
        })
    }
}

pub(super) struct Routing {
    pub inputs: Vec<[f32; 2]>,
    ids: Ids,
    tracks: Vec<usize>,
    router: Option<Router>,
}

impl Mix {
    pub fn read(path: &Path, output: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("opening mix {}", path.display()))?;
        ensure!(
            output.canonicalize().ok() != Some(path.canonicalize()?),
            "mix and output must be different files"
        );
        serde_json::from_reader(BufReader::new(file)).context("reading mix JSON")
    }

    /// Only stateful inserts need audio history before the selected range.
    pub(super) fn begin(&self, at: u64, tracks: &[Vec<Strip>], fps: FrameRate) -> u64 {
        if self.buses.iter().any(|b| !b.effects.is_empty()) {
            tracks
                .iter()
                .flatten()
                .map(|strip| boundary(strip.start, fps))
                .min()
                .unwrap_or(at)
                .min(at)
        } else {
            at
        }
    }

    pub(super) fn compile(&self, fps: FrameRate, count: usize, begin: u64) -> Result<Routing> {
        ensure!(
            self.routes.is_empty() || self.routes.len() == count,
            "mix.routes must have one bus per sound track or --audio input"
        );
        ensure!(self.buses.len() <= 64, "expected at most 64 buses");
        let mut ids = Ids::new();
        for spec in &self.buses {
            ensure!(!spec.name.trim().is_empty(), "empty audio bus name");
            ensure!(
                ids.insert(spec.name.clone(), ids.len()).is_none(),
                "duplicate audio bus {:?}",
                spec.name
            );
        }
        let next = ids.len();
        let master = *ids.entry("master".to_owned()).or_insert(next);
        let mut buses = vec![Bus::default(); ids.len()];
        for (i, spec) in self.buses.iter().enumerate() {
            ensure!(
                i != master || (!spec.send_only && spec.output.is_none()),
                "master must be the final output"
            );
            ensure!(
                !spec.send_only || spec.output.is_none(),
                "send_only conflicts with output on {:?}",
                spec.name
            );
            let output = if i == master || spec.send_only {
                None
            } else {
                Some(lookup(&ids, spec.output.as_deref().unwrap_or("master"))?)
            };
            let mut sends = Vec::new();
            for send in &spec.sends {
                sends.push(Send {
                    bus: lookup(&ids, &send.bus)?,
                    gain_db: send.gain_db.compile(fps)?,
                    pre_fader: send.pre_fader,
                });
            }
            buses[i] = Bus {
                output,
                sends,
                gain_db: spec.gain_db.compile(fps)?,
                pan: spec.pan.compile(fps)?,
                effects: spec
                    .effects
                    .iter()
                    .map(|fx| fx.compile(&ids))
                    .collect::<Result<_>>()?,
            };
        }
        let tracks = if self.routes.is_empty() {
            vec![master; count]
        } else {
            self.routes
                .iter()
                .map(|name| lookup(&ids, name))
                .collect::<Result<_>>()?
        };
        let inputs = vec![[0.; 2]; buses.len()];
        let router = if self.buses.is_empty() {
            None
        } else {
            Some(Router::new_at(buses, master, begin)?)
        };
        Ok(Routing {
            router,
            ids,
            tracks,
            inputs,
        })
    }
}

impl Routing {
    pub fn destination(&self, track: usize, strip: &Strip) -> Result<usize> {
        match &strip.bus {
            Some(bus) => lookup(&self.ids, bus),
            None => Ok(self.tracks[track]),
        }
    }

    pub fn output(&mut self) -> Result<[f32; 2]> {
        if let Some(router) = &mut self.router {
            Ok(router.process(&self.inputs)?)
        } else {
            let direct = self.inputs[0];
            ensure!(direct.iter().all(|v| v.is_finite()), "nonfinite direct mix");
            Ok(direct)
        }
    }
}

//! Frame-timed project audio backed by the Rust timeline mixer.
mod envelope;
mod routing;
mod sampler;
mod sidechain;

use super::Args;
use crate::plate::transform::Curve;
use anyhow::{Context, Result, ensure};
use envelope::Level;
use ironshot::{
    animation::FrameRate,
    edit::{Clip, Fades, Pcm, Timeline, Track},
};
pub use routing::Mix;
use sampler::{Trigger, Voice};
use serde::Deserialize;
use sidechain::{Duck, Sidechain};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
pub const RATE: u32 = 48_000;

pub(crate) fn unity() -> Curve {
    Curve::Constant(0.)
}

pub(crate) fn sample_offset<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<i32>, D::Error> {
    let n = i32::deserialize(input)?;
    if (-480_000..=480_000).contains(&n) {
        Ok(Some(n))
    } else {
        Err(serde::de::Error::custom(
            "audio_offset_samples must be in -480000..480000",
        ))
    }
}

fn boundary(frame: u32, fps: FrameRate) -> u64 {
    fps.first_sample(u64::from(frame), RATE)
}

fn gain(db: f32) -> Result<f32> {
    ensure!((-120.0..=36.).contains(&db), "gain_db must be in -120..36");
    Ok(10_f32.powf(db / 20.))
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Strip {
    input: PathBuf,
    start: u32,
    end: u32,
    #[serde(default)]
    offset: f64,
    #[serde(default)]
    gain_db: Level,
    #[serde(default)]
    equal_power_fades: bool,
    #[serde(default, deserialize_with = "sample_offset")]
    audio_offset_samples: Option<i32>,
    bus: Option<String>,
    #[serde(default)]
    gain_keys: Vec<(u32, f32)>,
    #[serde(default)]
    pan_keys: Vec<(u32, f32)>,
    pan: Option<f32>,
    bpm: Option<f64>,
    triggers: Option<Vec<Trigger>>,
    #[serde(default)]
    align_onset: bool,
    duck: Option<Duck>,
    #[serde(default)]
    fade_in: u32,
    #[serde(default)]
    fade_out: u32,
    /// Output frame relative to clip start, source seconds relative to offset.
    #[serde(default)]
    keys: Vec<(u32, f64)>,
}
fn seconds(v: f64) -> Result<Duration> {
    ensure!(
        (0.0..=86_400.).contains(&v),
        "source time outside 0..86400 seconds"
    );
    Ok(Duration::from_secs_f64(v))
}
pub(super) fn decode(source: &Path, dir: &Path, budget: &mut usize) -> Result<Vec<[f32; 2]>> {
    let path = dir.join("input.pcm");
    let duration = *budget as f64 / RATE as f64;
    ensure!(duration > 0., "project audio decoding budget exceeded");
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-y",
            "-protocol_whitelist",
            "file,pipe",
            "-i",
        ])
        .arg(std::path::absolute(source)?)
        .args([
            "-map",
            "0:a:0",
            "-t",
            &format!("{:.6}", duration + 1.),
            "-ac",
            "2",
            "-ar",
            "48000",
            "-f",
            "f32le",
        ])
        .arg(&path)
        .status()
        .context("decoding project audio requires ffmpeg on PATH")?;
    ensure!(
        status.success(),
        "audio decode failed for {}",
        source.display()
    );
    let file = File::open(path)?;
    let bytes = file.metadata()?.len();
    ensure!(
        bytes.is_multiple_of(8) && bytes / 8 <= *budget as u64,
        "project audio exceeds 512 MiB of stereo PCM"
    );
    let frames = (bytes / 8) as usize;
    *budget -= frames;
    let mut decoded = Vec::with_capacity(frames);
    let mut input = BufReader::new(file);
    for _ in 0..frames {
        let mut pair = [0u8; 8];
        input.read_exact(&mut pair)?;
        let values = pair.as_chunks::<4>().0;
        let stereo = [f32::from_le_bytes(values[0]), f32::from_le_bytes(values[1])];
        ensure!(
            stereo.iter().all(|v| v.is_finite()),
            "non-finite audio sample"
        );
        decoded.push(stereo);
    }
    Ok(decoded)
}

struct Mixer {
    timeline: Timeline,
    voices: Vec<Voice>,
    buffers: Vec<Vec<[f32; 2]>>,
    destinations: Vec<usize>,
}

impl Mixer {
    fn sample(
        &self,
        index: u64,
        duck: &mut [Option<Sidechain>],
        inputs: &mut [[f32; 2]],
    ) -> Result<()> {
        inputs.fill([0.; 2]);
        for track in &self.timeline.tracks {
            for sample in track.audio_samples(index, RATE)? {
                let value = self.voices[sample.source].read(&self.buffers, index, sample);
                let level = match &mut duck[sample.source] {
                    Some(sidechain) => sidechain.gain(index, self)?,
                    None => 1.,
                };
                let output = &mut inputs[self.destinations[sample.source]];
                output[0] += value[0] * level;
                output[1] += value[1] * level;
            }
        }
        Ok(())
    }
}

pub fn compose(args: &Args, dir: &Path, dest: &Path, start: u64, count: u64) -> Result<()> {
    let rate = args.rate()?;
    let direct;
    let (root, tracks) = if args.sound.is_empty() {
        let end = args
            .at
            .checked_add(args.frames)
            .context("audio range overflow")?;
        direct = args
            .audio
            .iter()
            .map(|input| {
                vec![Strip {
                    input: input.clone(),
                    end,
                    ..Default::default()
                }]
            })
            .collect::<Vec<_>>();
        (Path::new(""), &direct)
    } else {
        let base = args
            .project
            .as_deref()
            .and_then(Path::parent)
            .context("project location")?;
        (base, &args.sound)
    };
    let passthrough = Mix::default();
    let spec = args.sound_mix.as_ref().unwrap_or(&passthrough);
    let begin = spec.begin(start, tracks, rate);
    let mut routing = spec.compile(rate, tracks.len(), begin)?;
    let mut buffers = Vec::new();
    let mut destinations = Vec::new();
    let mut timeline = Timeline::default();
    let mut voices = Vec::new();
    let mut duck = Vec::new();
    let mut ids = HashMap::new();
    let mut budget = 512 * 1024 * 1024 / 8;
    for (track_id, playlist) in tracks.iter().enumerate() {
        let mut track = Track::default();
        for strip in playlist {
            destinations.push(routing.destination(track_id, strip)?);
            let path = root.join(&strip.input);
            let key = path
                .canonicalize()
                .with_context(|| format!("opening {}", path.display()))?;
            ensure!(
                path.is_file() && args.output.canonicalize().ok().as_ref() != Some(&key),
                "audio input must be a distinct local file"
            );
            ensure!(
                strip.start < strip.end && strip.end <= 1_000_000,
                "invalid sound interval"
            );
            let mut clip = Clip::new(
                voices.len(),
                rate.time(strip.start.into())..rate.time(strip.end.into()),
            );
            if !strip.equal_power_fades {
                clip.audio_fades = Fades {
                    fade_in: rate.time(strip.fade_in.into()),
                    fade_out: rate.time(strip.fade_out.into()),
                };
            }
            clip.gain = strip.gain_db.base_gain()?;
            let offset = seconds(strip.offset)?;
            if strip.keys.is_empty() {
                let duration = clip.span.end - clip.span.start;
                clip.remap = vec![(Duration::ZERO, offset), (duration, offset + duration)];
            } else {
                for &(frame, t) in &strip.keys {
                    ensure!(frame <= strip.end - strip.start, "sound key outside strip");
                    let local = rate.time((strip.start + frame).into()) - clip.span.start;
                    clip.remap.push((local, offset + seconds(t)?));
                }
            }
            let source = if let Some(&id) = ids.get(&key) {
                id
            } else {
                let id = buffers.len();
                buffers.push(decode(&path, dir, &mut budget)?);
                ids.insert(key, id);
                id
            };
            voices.push(
                Voice::compile(strip, source, &buffers[source], rate)
                    .with_context(|| format!("preparing {}", path.display()))?,
            );
            duck.push(
                strip
                    .duck
                    .as_ref()
                    .map(|config| Sidechain::new(config, track_id, args, strip.start))
                    .transpose()?,
            );
            track.push(clip)?;
        }
        timeline.tracks.push(track);
    }
    let mixer = Mixer {
        timeline,
        voices,
        buffers,
        destinations,
    };
    let mut writer = BufWriter::new(File::create(dest)?);
    // Reconstruct envelopes and feedback tails before an extracted range.
    for index in begin..start + count {
        mixer.sample(index, &mut duck, &mut routing.inputs)?;
        let output = routing
            .output()
            .with_context(|| format!("mixing sample {index}"))?;
        if index >= start {
            for value in output {
                writer.write_all(&value.to_le_bytes())?;
            }
        }
    }
    writer.flush()?;
    Ok(())
}

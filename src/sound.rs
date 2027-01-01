//! Frame-timed project audio backed by the Rust timeline mixer.
use super::Args;
use anyhow::{Context, Result, ensure};
use ironshot::{
    animation::FrameRate,
    edit::{Clip, Fades, Pcm, Timeline, Track},
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
pub const RATE: u32 = 48_000;
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Strip {
    input: PathBuf,
    start: u32,
    end: u32,
    #[serde(default)]
    offset: f64,
    #[serde(default)]
    gain_db: f32,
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
fn decode(source: &Path, dir: &Path, budget: &mut usize) -> Result<Vec<[f32; 2]>> {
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

pub fn compose(args: &Args, dir: &Path, dest: &Path, start: u64, count: u64) -> Result<()> {
    let rate = FrameRate::new(args.fps, 1)?;
    let root = args
        .project
        .as_deref()
        .and_then(Path::parent)
        .context("project location")?;
    let mut buffers = Vec::new();
    let mut timeline = Timeline::default();
    let mut ids = HashMap::new();
    let mut budget = 512 * 1024 * 1024 / 8;
    for playlist in &args.sound {
        let mut track = Track::default();
        for strip in playlist {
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
            ensure!(
                (-120.0..=36.).contains(&strip.gain_db),
                "gain_db must be in -120..36"
            );
            let mut clip = Clip::new(
                0,
                rate.time(strip.start.into())..rate.time(strip.end.into()),
            );
            clip.audio_fades = Fades {
                fade_in: rate.time(strip.fade_in.into()),
                fade_out: rate.time(strip.fade_out.into()),
            };
            clip.gain = 10_f32.powf(strip.gain_db / 20.);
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
            clip.source = if let Some(&id) = ids.get(&key) {
                id
            } else {
                let id = buffers.len();
                buffers.push(decode(&path, dir, &mut budget)?);
                ids.insert(key, id);
                id
            };
            track.push(clip)?;
        }
        timeline.tracks.push(track);
    }
    let sources: Vec<_> = buffers
        .iter()
        .map(|b| Pcm {
            samples: b,
            sample_rate: RATE,
        })
        .collect();
    let mut writer = BufWriter::new(File::create(dest)?);
    let mut chunk = [[0.; 2]; 4096];
    let mut position = 0;
    while position < count {
        let n = (count - position).min(chunk.len() as u64) as usize;
        timeline.mix_into(&sources, RATE, start + position, &mut chunk[..n])?;
        for value in chunk[..n].iter().flatten() {
            writer.write_all(&value.to_le_bytes())?;
        }
        position += n as u64;
    }
    writer.flush()?;
    Ok(())
}

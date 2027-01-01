//! Native Blender input. Keep Blender's scene graph, timeline, compositing
//! and color management intact. Only encoded media needs an Ironshot Frame.
mod worker;

use super::{Args, output::Output};
use anyhow::{Context, Result, bail, ensure};
use clap::{ArgMatches, CommandFactory, parser::ValueSource};
use ironshot::Frame;
use serde::Deserialize;
use serde_json::json;
use std::{fs, path::Path, time::Instant};
use tempfile::NamedTempFile;
use worker::Worker;

#[derive(Deserialize)]
struct SceneInfo {
    width: u32,
    height: u32,
    start: u32,
    end: u32,
    step: u32,
    fps: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Png,
    Exr,
    Sequence,
    ExrSequence,
    Media,
    Bench,
}

fn explicit(matches: &ArgMatches, name: &str) -> bool {
    matches.value_source(name) == Some(ValueSource::CommandLine)
}

impl Target {
    fn parse(args: &Args, matches: &ArgMatches) -> Result<Self> {
        // Reject any Ironshot-only switch, including future options, instead
        // of silently ignoring a requested effect or renderer.
        for arg in Args::command().get_arguments() {
            let name = arg.get_id().as_str();
            if !explicit(matches, name) {
                continue;
            }
            match name {
                "input" | "output" | "width" | "height" | "frames" | "at" | "fps" | "cycles"
                | "gpu" | "trace" | "bounces" | "adaptive" | "denoise" | "transparent"
                | "exposure" | "hevc" | "audio" | "lufs" | "bench" | "exr_sequence"
                | "multilayer" => {}
                name => bail!(
                    "--{} is unsupported for .blend input",
                    name.replace('_', "-")
                ),
            }
        }
        let ext = args
            .output
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase);
        let target = if args.bench {
            Self::Bench
        } else {
            match ext.as_deref() {
                Some("png") => Self::Png,
                Some("exr") => Self::Exr,
                Some("gif" | "mp4" | "mov") => Self::Media,
                None if args.exr_sequence => Self::ExrSequence,
                None => Self::Sequence,
                _ => bail!("use .png, .exr, .gif, .mp4, .mov, or a directory for .blend input"),
            }
        };
        ensure!(
            !args.multilayer || target.exr(),
            "--multilayer requires .exr or --exr-sequence"
        );
        ensure!(
            args.lufs.is_none() || !args.audio.is_empty(),
            "--lufs requires supplied audio"
        );
        ensure!(
            !args.exr_sequence || target == Self::ExrSequence,
            "--exr-sequence requires a directory"
        );
        ensure!(
            !args.hevc || (ext.as_deref() == Some("mp4") && !args.bench),
            "--hevc requires MP4 output"
        );
        ensure!(
            args.audio.is_empty() || (matches!(ext.as_deref(), Some("mp4" | "mov")) && !args.bench),
            "--audio requires MP4 or MOV output"
        );
        ensure!(
            !explicit(matches, "trace") || (1..=16_777_216).contains(&args.trace),
            "--trace requires 1..=16777216 Cycles samples"
        );
        ensure!(
            args.exposure
                .is_none_or(|x| x.is_finite() && (-32.0..=32.0).contains(&x)),
            "exposure must be between -32 and 32"
        );
        ensure!(
            !target.exr() || args.exposure.is_none(),
            "EXR is scene-linear, omit --exposure"
        );
        ensure!(
            !target.still() || !explicit(matches, "frames") || args.frames == 1,
            "use a directory or movie for multiple frames"
        );
        Ok(target)
    }

    fn still(self) -> bool {
        matches!(self, Self::Png | Self::Exr)
    }
    fn exr(self) -> bool {
        matches!(self, Self::Exr | Self::ExrSequence)
    }
}

impl SceneInfo {
    fn configure(&self, args: &mut Args, matches: &ArgMatches, target: Target) -> Result<()> {
        ensure!(
            self.step > 0 && self.end >= self.start && self.width > 0 && self.height > 0,
            "invalid Blender timeline or resolution"
        );
        let scaled = |value: u32, from: u32, to: u32| {
            (value as f64 * to as f64 / from as f64).round() as u32
        };
        (args.width, args.height) = match (explicit(matches, "width"), explicit(matches, "height"))
        {
            (false, false) => (self.width, self.height),
            (true, false) => (args.width, scaled(args.width, self.width, self.height)),
            (false, true) => (scaled(args.height, self.height, self.width), args.height),
            (true, true) => (args.width, args.height),
        };
        ensure!(
            [args.width, args.height]
                .iter()
                .all(|v| (4..=65536).contains(v)),
            "Blender needs dimensions from 4 to 65536"
        );
        if !explicit(matches, "at") {
            args.at = self.start;
        }
        ensure!(
            args.at <= self.end,
            "requested frame exceeds the Blender timeline"
        );
        let remaining = (self.end - args.at) / self.step + 1;
        args.frames = if target.still() {
            1
        } else if explicit(matches, "frames") {
            args.frames
        } else {
            remaining
        };
        ensure!(
            args.frames <= remaining && args.frames <= 1_000_000,
            "requested range exceeds the Blender timeline or 1000000 frames"
        );
        if target == Target::Media && !explicit(matches, "fps") {
            let rate = self.fps / f64::from(self.step);
            ensure!(
                rate.is_finite()
                    && (1.0..=240.0).contains(&rate)
                    && (rate - rate.round()).abs() < 1e-5,
                "choose an integer playback rate with --fps or export a frame sequence"
            );
            args.fps = rate.round() as u32;
        }
        Ok(())
    }
}

// Publish only complete files. Replacing the directory entry also avoids
// following a pre-existing hard link or symlink back into the input scene.
fn staging(path: &Path) -> Result<NamedTempFile> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let suffix = path
        .extension()
        .context("expected output extension")?
        .to_string_lossy();
    Ok(tempfile::Builder::new()
        .suffix(&format!(".{suffix}"))
        .tempfile_in(parent)?)
}

fn publish(frame: &Path, destination: &Path) -> Result<()> {
    let mut temp = staging(destination)?;
    std::io::copy(&mut fs::File::open(frame)?, temp.as_file_mut())?;
    temp.persist(destination)?;
    Ok(())
}

pub(super) fn run(args: &Args, matches: &ArgMatches) -> Result<()> {
    let target = Target::parse(args, matches)?;
    let input = args.input.as_deref().context("missing .blend input")?;
    ensure!(
        input.is_file(),
        "cannot open .blend scene {}",
        input.display()
    );
    let source = input.canonicalize()?;
    if let Ok(destination) = args.output.canonicalize() {
        ensure!(
            destination != source,
            "output would overwrite the .blend input"
        );
        for audio in &args.audio {
            ensure!(
                destination != audio.canonicalize()?,
                "output would overwrite an audio input"
            );
        }
    }
    let mut args = args.clone();
    let (mut worker, scene) =
        Worker::open(input).with_context(|| format!("opening {}", input.display()))?;
    scene.configure(&mut args, matches, target)?;
    let image = worker.configure(json!({
        "size":[args.width,args.height], "exr":target.exr(), "multilayer":args.multilayer, "bench":args.bench,
        "gpu":args.gpu,"samples":explicit(matches,"trace").then_some(args.trace),
        "bounces":args.bounces,"denoise":args.denoise,"adaptive":args.adaptive,
        "transparent":args.transparent,"exposure":args.exposure,
    }))?;

    let first = args.at;
    let destination = args.output.clone();
    let media = if target == Target::Media {
        let temp = staging(&destination)?;
        args.output = temp.path().to_owned();
        // Audio starts at the beginning of the source timeline.
        args.at = first.saturating_sub(scene.start) / scene.step;
        let frame = Frame::new(args.width, args.height)?;
        Some((temp, frame, Output::new(&args)?))
    } else {
        None
    };
    if matches!(target, Target::Sequence | Target::ExrSequence) {
        fs::create_dir_all(&destination)?;
    }
    let mut media = media;
    let started = Instant::now();
    for i in 0..args.frames {
        let index = first + i * scene.step;
        worker
            .render(index)
            .with_context(|| format!("rendering Blender frame {index}"))?;
        if let Some((_, frame, out)) = &mut media {
            let rgba = image::open(&image)?.into_rgba8();
            ensure!(
                rgba.dimensions() == (args.width, args.height),
                "unexpected Blender output dimensions"
            );
            frame.replace_rgba(rgba.as_raw())?;
            out.write(frame, u64::from(i), args.rate()?)?;
        } else if target.still() {
            publish(&image, &destination)?;
        } else if target != Target::Bench {
            let ext = if target.exr() { "exr" } else { "png" };
            let path = destination.join(format!("f{index:06}.{ext}"));
            ensure!(
                path.canonicalize().ok().as_ref() != Some(&source),
                "frame {index} would overwrite the .blend input"
            );
            publish(&image, &path)?;
        }
    }
    worker.finish()?;
    if let Some((temp, _, out)) = media {
        out.finish()?;
        temp.persist(destination)?;
    }
    eprintln!(
        "{} Blender frame(s) at {}x{} in {:.2}s",
        args.frames,
        args.width,
        args.height,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

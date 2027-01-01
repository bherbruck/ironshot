//! Front-end for both native and translated Bloodshot projects.
mod captions;
mod init;
mod ops;
mod package;
mod sample;
pub(crate) use sample::MovieIndex;
mod svg;
use super::{Prepared, prepare};
use anyhow::{Context, Result, ensure};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use ironshot::animation::FrameRate;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

#[derive(Debug, Clone, Subcommand)]
pub(crate) enum Command {
    /// Lay out captions from timed words or SubRip subtitles.
    Captions(captions::Options),
    /// Import vector artwork as editable paths.
    Svg(svg::Options),
    /// Apply a JSON edit list to a Bloodshot v1 document and write a new revision.
    Apply(ops::Apply),
    /// Start a Bloodshot v1 timeline from local media.
    Init(init::Options),
    /// Check the project and prepare its shots without rendering.
    Validate(Input),
    /// Map a clip to source pictures, projected positions and timed events.
    Sample(sample::Options),
    /// Show resolved tracks, markers or the layers active at a frame.
    Inspect {
        #[command(flatten)]
        input: Input,
        /// Seek by frame, elapsed time or marker, e.g. f90, 250ms, 1.5s or @cut.
        #[arg(long)]
        at: Option<Position>,
        /// Omit track listings and report resolved marker frames with the summary.
        #[arg(long, visible_alias = "compact")]
        markers: bool,
    },
    /// Render a movie, audio file or frame sequence.
    Render {
        #[command(flatten)]
        job: Job,
        /// Maximum frames to render from --at.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=1_000_000))]
        limit: Option<u32>,
    },
    /// Render one PNG or linear EXR.
    Still(Job),
    /// Copy a resolved film and its local assets to a new Ironshot package directory.
    Package {
        #[command(flatten)]
        input: Input,
        /// New package directory.
        #[arg(short, long, visible_alias = "out")]
        output: PathBuf,
    },
    /// Check package contents, filenames and SHA-256 hashes without rendering.
    VerifyPackage { directory: PathBuf },
    /// Save resolved native film JSON, rebasing references to the new location.
    Convert {
        #[command(flatten)]
        input: Input,
        /// New JSON file. An existing file is never replaced.
        #[arg(short, long, visible_alias = "out")]
        output: PathBuf,
    },
}

#[derive(Clone, Debug, clap::Args)]
pub(crate) struct Input {
    /// Bloodshot v1 or native film JSON.
    file: PathBuf,
    /// Set a JSON value before resolving the project. Repeat for multiple fields.
    #[arg(long = "set", value_name = "PATH=JSON")]
    overrides: Vec<String>,
}

#[derive(Clone, Debug, clap::Args)]
pub(crate) struct Job {
    #[command(flatten)]
    input: Input,
    #[arg(short, long, visible_alias = "out")]
    output: PathBuf,
    /// First frame, elapsed time or marker, e.g. 90, f90, 250ms, 1.5s or @cut.
    #[arg(long, default_value = "0")]
    at: Position,
    /// Override project width.
    #[arg(long)]
    width: Option<u32>,
    /// Override project height.
    #[arg(long)]
    height: Option<u32>,
    /// Override the shutter sample count.
    #[arg(long)]
    shutter: Option<u8>,
    /// Path samples per pixel for 3D shots.
    #[arg(long)]
    trace: Option<u32>,
    /// Indirect scattering events per path (default 2 in Ironshot, 8 in Cycles).
    #[arg(long)]
    bounces: Option<u32>,
    /// Train a diffuse path guide for CPU or GPU tracing.
    ///
    /// Use 1–10,000,000 extra CPU training paths per 3D view. Requires
    /// positive --trace samples and at least one bounce. Unavailable in Cycles.
    #[arg(long, value_name = "PATHS", conflicts_with = "cycles")]
    guide: Option<u32>,
    /// Refractive caustic photons per traced 3D shot (CPU up to 10,000,000, GPU up to 1,048,576).
    #[arg(long, value_name = "PHOTONS", conflicts_with = "cycles")]
    caustics: Option<u32>,
    /// Caustic gathering radius in scene units (default automatic).
    #[arg(long, requires = "caustics")]
    caustic_radius: Option<f32>,
    /// Use GPU rasterization or tracing.
    #[arg(long)]
    gpu: bool,
    /// Use Blender Cycles for 3D shots.
    #[arg(long)]
    cycles: bool,
    /// Enable Cycles shadow caustics (MNEE) on lamps and glass parts.
    #[arg(long, requires = "cycles", conflicts_with = "caustics")]
    shadow_caustics: bool,
    /// Denoise path-traced 3D shots.
    #[arg(long)]
    denoise: bool,
    /// Denoise native traced 3D shots with Open Image Denoise 2.
    #[arg(long, conflicts_with = "cycles")]
    oidn: bool,
    /// OIDN device, independent of --gpu. Defaults to CPU.
    #[arg(long, requires = "oidn", value_enum)]
    oidn_device: Option<ironshot::denoise::OidnDevice>,
}

#[derive(Debug, Clone)]
pub(crate) enum Position {
    Frame(u32),
    Marker(String),
    Time(Duration),
}

impl FromStr for Position {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        if let Some(name) = text.strip_prefix('@') {
            ensure!(!name.is_empty(), "expected a marker name after @");
            return Ok(Self::Marker(name.into()));
        }
        if let Some(time) = text.strip_suffix('s') {
            let (number, scale) = time.strip_suffix('m').map_or((time, 1.), |ms| (ms, 1000.));
            let seconds = number
                .parse::<f64>()
                .context("expected a duration in ms or s")?
                / scale;
            return Ok(Self::Time(
                Duration::try_from_secs_f64(seconds)
                    .context("expected a finite nonnegative duration")?,
            ));
        }
        let frame = text.strip_prefix('f').unwrap_or(text);
        Ok(Self::Frame(
            frame
                .parse()
                .context("use a frame, f90, 250ms, 1.5s or @marker")?,
        ))
    }
}

impl Position {
    fn resolve(&self, rate: FrameRate, markers: &BTreeMap<String, u32>) -> Result<u32> {
        match self {
            Self::Frame(index) => Ok(*index),
            Self::Marker(name) => markers
                .get(name)
                .copied()
                .with_context(|| format!("unknown project marker @{name}")),
            Self::Time(time) => {
                // Bloodshot time literals seek to the nearest frame, with
                // half frames rounded forward even at NTSC rates.
                let ticks = time.as_nanos() * u128::from(rate.numerator());
                let period = 1_000_000_000 * u128::from(rate.denominator());
                ((ticks + period / 2) / period)
                    .try_into()
                    .context("time exceeds the frame range")
            }
        }
    }
}

impl Command {
    pub(crate) fn run(self) -> Result<()> {
        match self {
            Self::Init(options) => options.run(),
            Self::Captions(options) => options.run(),
            Self::Svg(options) => options.run(),
            Self::Apply(batch) => batch.run(),
            Self::Validate(input) => input.report(None, true),
            Self::Sample(options) => options.run(),
            Self::Inspect { input, at, markers } => input.report(at, markers),
            Self::Render { job, limit } => job.render(limit),
            Self::Still(job) => {
                ensure!(
                    job.output.extension().is_some_and(
                        |e| e.eq_ignore_ascii_case("png") || e.eq_ignore_ascii_case("exr")
                    ),
                    "project still requires a PNG or EXR output"
                );
                job.render(Some(1))
            }
            Self::Convert { input, output } => input.convert(&output),
            Self::Package { input, output } => package::write(&input, &output),
            Self::VerifyPackage { directory } => package::verify(&directory),
        }
    }
}

impl Input {
    fn prepare(&self) -> Result<Prepared> {
        prepare(&self.file, &self.overrides)
            .with_context(|| format!("preparing {}", self.file.display()))
    }

    fn report(&self, at: Option<Position>, compact: bool) -> Result<()> {
        let Prepared {
            film,
            size,
            shutter,
            markers,
        } = self.prepare()?;
        if let Some(names) = film.get("bin") {
            ensure!(at.is_none(), "empty media bin has no frames");
            println!(
                "{}",
                json!({"valid":true,"size":size,"rate":film["rate"],"frames":0,"shots":0,
                "media":names,"markers":markers,"picture_tracks":0,"sound_tracks":0})
            );
            return Ok(());
        }
        let mut args = crate::Args::try_parse_from(["ironshot"])?;
        args.project = Some(self.file.clone());
        let [width, height] = size.unwrap_or([args.width, args.height]);
        args.width = width;
        args.height = height;
        let (samples, degrees) = shutter.unwrap_or((args.shutter, 180));
        args.shutter = samples;
        let edit = crate::project::Edit::load(
            &self.file,
            &args,
            width as f32 / height as f32,
            false,
            film.clone(),
        )?;
        let rate = edit.rate;
        let tracks = film["tracks"]
            .as_array()
            .context("expected picture tracks")?;
        let mut report = json!({
            "valid": true,
            "size": [width, height],
            "rate": [rate.numerator(), rate.denominator()],
            "fps": rate.as_f64(),
            "frames": edit.end,
            "duration_seconds": rate.time(edit.end.into()).as_secs_f64(),
            "shutter_samples": samples,
            "shutter_deg": degrees,
            "picture_tracks": tracks.len(),
            "shots": tracks.iter().filter_map(Value::as_array).map(Vec::len).sum::<usize>(),
            "sound_tracks": edit.sound.len(),
            "sound_clips": edit.sound.iter().map(Vec::len).sum::<usize>(),
            "markers": markers,
        });
        if let Some(events) = film.get("events") {
            report["events"] = events.clone();
        }
        if let Some(position) = at {
            let frame = position.resolve(rate, &markers)?;
            ensure!(
                frame < edit.end,
                "frame {frame} is outside the project ({} frames)",
                edit.end
            );
            report["frame"] = json!(frame);
            report["time_seconds"] = json!(rate.time(frame.into()).as_secs_f64());
            report["active"] = active(&film["tracks"], frame);
            for layer in report["active"]
                .as_array_mut()
                .context("expected active layers")?
            {
                let clip = &layer["clip"];
                if let Some(id) = clip["composition"].as_str()
                    && let Some(mapping) = clip.get("plate_clock")
                {
                    let child = &film["compositions"][id];
                    let [n, d] = serde_json::from_value(child["rate"].clone())?;
                    let rate = FrameRate::new(n, d)?;
                    let mapping: crate::plate::Clock = serde_json::from_value(mapping.clone())?;
                    let delta = serde_json::from_value(layer["local_frame"].clone())?;
                    let index = u32::try_from(rate.frame_at(mapping.time(delta)?))?;
                    layer["comp_frame"] = json!(index);
                    layer["comp_layers"] = active(&child["tracks"], index);
                }
            }
            report["active_sound"] = active(&film["sound"], frame);
        } else if !compact {
            report["film"] = film;
        }
        println!("{report}");
        Ok(())
    }

    fn native(&self) -> Result<Value> {
        let Prepared {
            mut film,
            size,
            shutter,
            markers,
        } = self.prepare()?;
        if let Some(size) = size {
            film["size"] = json!(size);
        }
        if let Some((samples, degrees)) = shutter {
            film["shutter_samples"] = json!(samples);
            film["shutter_deg"] = json!(degrees);
        }
        if !markers.is_empty() {
            film["markers"] = json!(markers);
        }
        Ok(film)
    }

    fn convert(&self, output: &Path) -> Result<()> {
        let mut film = self.native()?;
        // Conversion has no renderer to compile these bindings later. Do
        // the same geometry and clock checks before persisting a film.
        for layer in pinned_layers(&film) {
            let start = layer["start"].as_u64().context("missing pin start")?;
            let length = layer["end"]
                .as_u64()
                .and_then(|n| n.checked_sub(start))
                .context("invalid pin duration")?;
            let canvas = serde_json::from_value(layer["plate_canvas"].clone())
                .context("pin requires plate_canvas")?;
            crate::plate::pin::Binding::new(&layer["pin"], length.try_into()?, canvas)?;
        }
        ensure!(
            film.get("bin").is_none(),
            "add clips before converting a bin"
        );
        let target = parent(output);
        fs::create_dir_all(target)?;
        let base = relative_base(&parent(&self.file).canonicalize()?, &target.canonicalize()?);
        rebase(&mut film, &base)?;
        let mut temp = tempfile::NamedTempFile::new_in(target)?;
        {
            let mut writer = BufWriter::new(temp.as_file_mut());
            write_film(&mut writer, &film)?;
            writeln!(writer)?;
            writer.flush()?;
        }
        temp.persist_noclobber(output)
            .with_context(|| format!("creating {} without overwriting", output.display()))?;
        Ok(())
    }
}

fn pinned_layers(film: &Value) -> impl Iterator<Item = &Value> {
    std::iter::once(film)
        .chain(
            film["compositions"]
                .as_object()
                .into_iter()
                .flat_map(|c| c.values()),
        )
        .flat_map(|f| f["tracks"].as_array().into_iter().flatten())
        .flat_map(|row| row.as_array().into_iter().flatten())
        .filter(|layer| !layer["pin"].is_null())
}

fn write_film(output: &mut impl Write, film: &Value) -> Result<()> {
    // Indentation can multiply the size of a dense grid several times,
    // making the same native document too large to open in the browser.
    if pinned_layers(film).next().is_some() {
        serde_json::to_writer(output, film)?;
    } else {
        serde_json::to_writer_pretty(output, film)?;
    }
    Ok(())
}

fn active(tracks: &Value, frame: u32) -> Value {
    let mut layers = Vec::new();
    for (track, row) in tracks.as_array().into_iter().flatten().enumerate() {
        for (index, clip) in row.as_array().into_iter().flatten().enumerate() {
            if let (Some(start), Some(end)) = (clip["start"].as_u64(), clip["end"].as_u64())
                && (start..end).contains(&u64::from(frame))
            {
                layers.push(json!({
                    "track": track,
                    "index": index,
                    "local_frame": u64::from(frame) - start,
                    "clip": clip,
                }));
            }
        }
    }
    Value::Array(layers)
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

// Only resolve the project directories. A path containing #### is a pattern
// and must never be canonicalized as a concrete source file.
fn relative_base(source: &Path, destination: &Path) -> PathBuf {
    let mut prefix = PathBuf::new();
    for ancestor in destination.ancestors() {
        if let Ok(suffix) = source.strip_prefix(ancestor) {
            return prefix.join(suffix);
        }
        prefix.push("..");
    }
    source.to_owned() // different Windows volumes
}

pub(super) fn rebase(film: &mut Value, base: &Path) -> Result<()> {
    visit_files(film, |value, _| {
        let path = Path::new(value.as_str().context("expected an asset filename")?);
        if !path.is_absolute() {
            let joined = base.join(path);
            let text = joined.to_str().context("asset paths must be UTF-8")?;
            // Keep relative references portable when exporting on Windows.
            *value = Value::String(if cfg!(windows) && joined.is_relative() {
                text.replace('\\', "/")
            } else {
                text.to_owned()
            });
        }
        Ok(())
    })
}

#[derive(Clone, Copy)]
enum Kind {
    Font,
    Cube,
    Model,
    Plate,
    Sound,
}

fn visit_files(
    film: &mut Value,
    mut change: impl FnMut(&mut Value, Kind) -> Result<()>,
) -> Result<()> {
    if let Some(children) = film.get_mut("compositions") {
        for child in children
            .as_object_mut()
            .context("expected child films")?
            .values_mut()
        {
            ensure!(
                child.get("compositions").is_none(),
                "only one level of child compositions is supported"
            );
            visit_tracks(child, &mut change)?;
        }
    }
    visit_tracks(film, change)
}
fn visit_tracks(
    film: &mut Value,
    mut change: impl FnMut(&mut Value, Kind) -> Result<()>,
) -> Result<()> {
    if let Some(map) = film.get_mut("luts") {
        for path in map.as_object_mut().context("invalid LUT map")?.values_mut() {
            change(path, Kind::Cube)?;
        }
    }
    for key in ["tracks", "sound"] {
        let audio = key == "sound";
        let Some(rows) = film.get_mut(key) else {
            continue;
        };
        for row in rows.as_array_mut().context("expected an array of tracks")? {
            for clip in row.as_array_mut().context("expected an array of clips")? {
                if crate::plate::custom_font(&clip["generator"]).is_some() {
                    change(&mut clip["generator"]["font"], Kind::Font)?;
                }
                for key in ["input", "plate"] {
                    if let Some(path) = clip.get_mut(key).filter(|v| !v.is_null()) {
                        change(
                            path,
                            if key == "plate" {
                                Kind::Plate
                            } else if audio {
                                Kind::Sound
                            } else {
                                Kind::Model
                            },
                        )?;
                    }
                }
                if let Some(files) = clip.get_mut("plate_files").filter(|v| !v.is_null()) {
                    for file in files
                        .as_array_mut()
                        .context("expected a plate_files array")?
                    {
                        change(file, Kind::Plate)?;
                    }
                }
            }
        }
    }
    Ok(())
}

impl Job {
    fn start(&self) -> Result<u32> {
        // Ordinary frame numbers need no early read or second media probe.
        if let Position::Frame(frame) = self.at {
            return Ok(frame);
        }
        let project = self.input.prepare()?;
        let film = project.film;
        let rate = if let Some(value) = film.get("rate").filter(|v| !v.is_null()) {
            let [n, d] = serde_json::from_value::<[u32; 2]>(value.clone())?;
            FrameRate::new(n, d)?
        } else {
            let fps = match film.get("fps").filter(|v| !v.is_null()) {
                Some(fps) => serde_json::from_value(fps.clone())?,
                None => crate::Args::try_parse_from(["ironshot"])?.fps,
            };
            FrameRate::new(fps, 1)?
        };
        self.at.resolve(rate, &project.markers)
    }

    fn render(self, limit: Option<u32>) -> Result<()> {
        let start = self.start()?;
        // Parse the renderer flags through its own command so default values,
        // explicit overrides and all cross-option checks retain their meaning.
        let mut argv: Vec<OsString> = vec![
            "ironshot".into(),
            "--project".into(),
            self.input.file.into_os_string(),
            "--at".into(),
            start.to_string().into(),
            "-o".into(),
            self.output.into_os_string(),
        ];
        for item in self.input.overrides {
            argv.push("--set".into());
            argv.push(item.into());
        }
        for (name, value) in [
            ("--limit", limit),
            ("--width", self.width),
            ("--height", self.height),
            ("--shutter", self.shutter.map(u32::from)),
            ("--trace", self.trace),
            ("--bounces", self.bounces),
            ("--guide", self.guide),
            ("--caustics", self.caustics),
        ] {
            if let Some(n) = value {
                argv.push(name.into());
                argv.push(n.to_string().into());
            }
        }
        if let Some(radius) = self.caustic_radius {
            argv.push(format!("--caustic-radius={radius}").into());
        }
        if let Some(device) = self.oidn_device {
            argv.push("--oidn-device".into());
            argv.push(device.to_possible_value().unwrap().get_name().into());
        }
        for (name, enabled) in [
            ("--gpu", self.gpu),
            ("--cycles", self.cycles),
            ("--shadow-caustics", self.shadow_caustics),
            ("--denoise", self.denoise),
            ("--oidn", self.oidn),
        ] {
            if enabled {
                argv.push(name.into());
            }
        }
        crate::execute(crate::Args::command().try_get_matches_from(argv)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_use_the_project_clock_and_half_open_clips() {
        let rate = FrameRate::new(24_000, 1001).unwrap();
        let markers = BTreeMap::from([("edit".into(), 12)]);
        let seek = |s: &str| s.parse::<Position>()?.resolve(rate, &markers);
        for (text, frame) in [
            ("f90", 90),
            ("90", 90),
            ("@edit", 12),
            ("250ms", 6),
            ("1.001s", 24),
            ("1.5s", 36),
        ] {
            assert_eq!(seek(text).unwrap(), frame);
        }
        for text in [
            "@",
            "@missing",
            "f-1",
            "-1ms",
            "NaNs",
            "infs",
            "100000000000s",
        ] {
            assert!(seek(text).is_err());
        }
        let clips = json!([[{"start": 1, "end": 4}, {"start": 3, "end": 8}]]);
        assert_eq!(active(&clips, 3).as_array().unwrap().len(), 2);
        let tail = active(&clips, 4);
        assert_eq!(tail.as_array().unwrap().len(), 1);
        assert_eq!(tail[0]["local_frame"], 1);
    }

    #[test]
    fn conversion_rebases_all_assets_and_never_replaces_an_existing_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("original");
        fs::create_dir(&source)?;
        let file = source.join("source.json");
        let doc = json!({
            "size": [320, 180],
            "markers": {"cut": 5},
            "shutter_samples": 2, "shutter_deg": 90,
            "tracks": [[
                {"start": 0, "end": 5, "input": "asset.glb"},
                {"start": 5, "end": 9, "plate": "f####.png"},
                {"start": 9, "end": 11, "plate_files": ["x.png", "y.png"]}
            ]],
            "sound": [[{"start": 0, "end": 11, "input": "track.wav"}]]
        });
        fs::write(&file, serde_json::to_vec(&doc)?)?;
        let input = Input {
            file,
            overrides: vec!["markers.cut=7".into()],
        };
        let target = dir.path().join("converted/film.json");
        input.convert(&target)?;
        let bytes = fs::read(&target)?;
        let converted: Value = serde_json::from_slice(&bytes)?;
        let clips = &converted["tracks"][0];
        assert_eq!(clips[0]["input"], "../original/asset.glb");
        assert_eq!(clips[1]["plate"], "../original/f####.png");
        assert_eq!(
            clips[2]["plate_files"],
            json!(["../original/x.png", "../original/y.png"])
        );
        assert_eq!(converted["sound"][0][0]["input"], "../original/track.wav");
        assert_eq!(converted["markers"]["cut"], 7);
        for key in ["size", "shutter_samples", "shutter_deg"] {
            assert_eq!(converted[key], doc[key]);
        }
        assert!(input.convert(&target).is_err());
        assert_eq!(fs::read(&target)?, bytes);
        Ok(())
    }
}

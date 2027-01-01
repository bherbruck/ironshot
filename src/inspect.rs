//! Offline inspection of decoded images and per-frame render reporting.
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use ironshot::{
    Frame,
    qa::{self, History, Picture},
};
use serde_json::json;
use std::{
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

mod reference;
mod shader;
mod topology;

#[derive(Debug, Clone, Subcommand)]
pub(super) enum Command {
    /// Validate, inspect, convert and render Ironshot and Bloodshot v1 edits.
    #[command(subcommand)]
    Project(crate::bloodshot::Command),
    /// Search the Rust API, controls, example call sites and guides without a checkout.
    Catalog(crate::catalog::Search),
    /// Inspect shell orientation, boundaries, duplicate faces and intersections.
    Topology(topology::Options),
    /// Evaluate an exported Blender material at a UV or save a full channel.
    Shader(shader::Options),
    /// Package EXR light groups as an offline browser mixer with PNG and film JSON export.
    Relight {
        file: PathBuf,
        /// Include object and material selections from ranked EXR mattes.
        #[arg(long)]
        mattes: bool,
        #[arg(short, long, default_value = "relight.html")]
        output: PathBuf,
    },
    /// Measure a world-space gap between two picking IDs in an assembly.
    Clearance {
        file: PathBuf,
        a: u32,
        b: u32,
        /// Require at least this much separation in model units.
        #[arg(long, default_value_t = 0.)]
        minimum: f64,
        #[arg(long)]
        clip: Option<usize>,
        /// Seek the selected clip to this many seconds.
        #[arg(long, requires = "clip")]
        time: Option<f32>,
    },
    /// Inspect decoded audio levels and timing in a movie or sound file.
    Listen { file: PathBuf },
    /// Print PNG/JPEG measurements and an optional reference comparison as JSON.
    Measure {
        image: PathBuf,
        reference: Option<PathBuf>,
        /// Exclude pixels within this RGB distance of the reference corner.
        #[arg(long, requires = "reference")]
        mask_background: Option<u8>,
        /// Fail after printing the result if the RGB mean absolute error is higher.
        #[arg(long, requires = "reference")]
        max_mae: Option<f64>,
        #[arg(long, requires = "reference")]
        min_ssim: Option<f64>,
    },
    /// Inspect numbered PNG/JPEG frames and optionally compare a reference sequence.
    Qa {
        directory: PathBuf,
        /// Include a last-to-first seam measurement.
        #[arg(long = "loop")]
        looping: bool,
        /// Fail on a frame-to-frame luma jump above this mean level.
        #[arg(long)]
        max_step: Option<f64>,
        /// Fail on a one-frame luma excursion above this mean level.
        #[arg(long)]
        max_pop: Option<f64>,
        /// Fail if any frame differs from the first one.
        #[arg(long)]
        frozen: bool,
        /// Compare with a directory of matching frame indices and dimensions.
        #[arg(long, value_name = "DIRECTORY")]
        reference: Option<PathBuf>,
        /// Maximum RGB mean absolute error on every frame (0 to 255).
        #[arg(long, requires = "reference")]
        max_mae: Option<f64>,
        /// Maximum error in signed RGB changes (0 to 510), including the seam with --loop.
        #[arg(long, requires = "reference")]
        max_temporal_mae: Option<f64>,
        /// Minimum block SSIM on every frame (-1 to 1).
        #[arg(long, requires = "reference", allow_negative_numbers = true)]
        min_ssim: Option<f64>,
    },
}

fn decode(path: &Path) -> Result<image::RgbaImage> {
    let mut source = image::ImageReader::open(path)?.with_guessed_format()?;
    ensure!(
        matches!(
            source.format(),
            Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
        ),
        "expected PNG or JPEG"
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    source.limits(limits);
    Ok(source.decode()?.into_rgba8())
}
fn view(i: &image::RgbaImage) -> Result<Picture<'_>> {
    Ok(Picture::new(i.width(), i.height(), i.as_raw())?)
}

fn numbered(path: &Path) -> Option<(u64, String)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let prefix = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let id = stem[prefix.len()..].parse().ok()?;
    Some((id, prefix.to_owned()))
}

fn frames(directory: &Path) -> Result<Vec<(u64, PathBuf)>> {
    let mut files = Vec::new();
    let mut common = None;
    for file in
        fs::read_dir(directory).with_context(|| format!("reading {}", directory.display()))?
    {
        let path = file?.path();
        if path.is_file()
            && let Some((id, prefix)) = numbered(&path)
        {
            ensure!(
                common.as_ref().is_none_or(|p| p == &prefix),
                "ambiguous filename prefixes"
            );
            common = Some(prefix);
            files.push((id, path));
        }
    }
    ensure!(!files.is_empty(), "no numbered PNG or JPEG frames");
    files.sort_unstable();
    Ok(files)
}

fn scene_at(file: &Path, clip: Option<usize>, time: Option<f32>) -> Result<ironshot::Scene> {
    let Some(clip) = clip else {
        return Ok(ironshot::import::load(file)?);
    };
    let (mut scene, motion) = ironshot::import::load_animated(file, clip)?;
    let t = time.unwrap_or_default();
    ensure!((0.0..=motion.duration()).contains(&t), "time outside clip");
    motion.try_pose(&mut scene, t)?;
    Ok(scene)
}

impl Command {
    pub fn run(self) -> Result<()> {
        match self {
            Self::Catalog(search) => return search.run(),
            Self::Project(command) => return command.run(),
            Self::Topology(options) => return options.run(),
            Self::Shader(options) => return options.run(),
            Self::Relight {
                file,
                output,
                mattes,
            } => return crate::plate::studio::write(&file, &output, mattes),
            Self::Clearance {
                file,
                a,
                b,
                minimum,
                clip,
                time,
            } => {
                use ironshot::clearance::Surface;
                ensure!(
                    a != b && minimum.is_finite() && minimum >= 0.,
                    "use distinct part IDs and a finite nonnegative minimum"
                );
                let scene = scene_at(&file, clip, time)?;
                let surface = |id| -> Result<Surface> {
                    let part = scene
                        .instances
                        .iter()
                        .find(|p| p.visible && p.id == id)
                        .with_context(|| format!("missing part {id}"))?;
                    Ok(Surface::new(part)?)
                };
                let (left, right) = (surface(a)?, surface(b)?);
                let check = left.clearance(&right);
                let pass = check.minimum >= minimum;
                println!(
                    "{}",
                    json!({"ids":[a,b],"closed":[left.is_closed(),right.is_closed()],"gap":check.minimum,"penetrating_vertices":check.penetrating_vertices,"pass":pass})
                );
                ensure!(pass, "clearance below minimum");
            }
            Self::Listen { file } => println!("{}", super::audio::decoded_report(&file)?),
            Self::Measure {
                image,
                reference,
                mask_background,
                max_mae,
                min_ssim,
            } => {
                ensure!(
                    max_mae.is_none_or(|v| (0.0..=255.).contains(&v))
                        && min_ssim.is_none_or(|v| (-1.0..=1.).contains(&v)),
                    "invalid comparison threshold"
                );
                let data =
                    decode(&image).with_context(|| format!("decoding {}", image.display()))?;
                let picture = view(&data)?;
                let diff = if let Some(path) = reference {
                    let reference =
                        decode(&path).with_context(|| format!("decoding {}", path.display()))?;
                    Some(picture.compare(view(&reference)?, mask_background)?)
                } else {
                    None
                };
                let passed = diff.as_ref().is_none_or(|d| {
                    max_mae.is_none_or(|m| d.mae <= m) && min_ssim.is_none_or(|s| d.block_ssim >= s)
                });
                println!(
                    "{}",
                    json!({"metrics":picture.measure(),"difference":diff,"pass":passed})
                );
                ensure!(passed, "comparison exceeded thresholds");
            }
            Self::Qa {
                directory,
                looping,
                max_step,
                max_pop,
                frozen,
                reference,
                max_mae,
                max_temporal_mae,
                min_ssim,
            } => {
                ensure!(
                    [max_step, max_pop]
                        .into_iter()
                        .flatten()
                        .all(|v| (0.0..=255.).contains(&v)),
                    "invalid luma threshold"
                );
                let files = frames(&directory)?;
                ensure!(
                    !looping || files.len() > 1,
                    "a loop needs at least two frames"
                );
                let mut comparison = reference
                    .map(|dir| {
                        reference::Comparison::open(
                            &dir,
                            &files,
                            looping,
                            max_mae,
                            max_temporal_mae,
                            min_ssim,
                        )
                    })
                    .transpose()?;
                let mut history = History::default();
                let mut first = None;
                let mut problems = Vec::new();
                let stdout = std::io::stdout();
                let mut out = BufWriter::new(stdout.lock());
                for (i, (id, path)) in files.iter().enumerate() {
                    if i > 0 && files[i - 1].0.checked_add(1) != Some(*id) {
                        problems.push((*id, "nonconsecutive"));
                    }
                    let data =
                        decode(path).with_context(|| format!("decoding {}", path.display()))?;
                    let picture = view(&data)?;
                    let metrics = picture.measure();
                    let changes = history.push(picture)?;
                    let original = first.get_or_insert_with(|| metrics.rgba_sha256.clone());
                    if frozen && original != &metrics.rgba_sha256 {
                        problems.push((*id, "changed"));
                    }
                    if changes.luma_step.zip(max_step).is_some_and(|(v, m)| v > m) {
                        problems.push((*id, "jump"));
                    }
                    if changes
                        .previous_pop
                        .zip(max_pop)
                        .is_some_and(|(v, m)| v > m)
                    {
                        problems.push((files[i - 1].0, "pop"));
                    }
                    let mut record = json!({"frame":id,"metrics":metrics,"changes":changes});
                    if let Some(c) = &mut comparison {
                        c.frame(i, picture, &mut record, &mut problems)?;
                    }
                    writeln!(out, "{record}")?;
                }
                let seam = if looping { history.seam() } else { None };
                if seam.zip(max_step).is_some_and(|(v, m)| v > m) {
                    problems.push((files[0].0, "seam"));
                }
                let statistics = comparison.map(|c| c.finish(&mut problems));
                let mut summary = json!({"count":files.len(),"pass":problems.is_empty(),"problems":problems,"seam":seam});
                if let Some(stats) = statistics {
                    summary["comparison"] = stats;
                }
                writeln!(out, "{summary}")?;
                out.flush()?;
                ensure!(problems.is_empty(), "{} sequence issues", problems.len());
            }
        }
        Ok(())
    }
}

pub(super) struct Report<'a> {
    history: History,
    file: tempfile::NamedTempFile,
    path: &'a Path,
    count: u64,
}
impl<'a> Report<'a> {
    pub fn create(path: &'a Path) -> Result<Self> {
        ensure!(
            !path.exists(),
            "QA report already exists: {}",
            path.display()
        );
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Ok(Self {
            history: History::default(),
            file: tempfile::NamedTempFile::new_in(parent)?,
            path,
            count: 0,
        })
    }
    pub fn push(&mut self, frame: &Frame, index: u64) -> Result<()> {
        let picture = Picture::from_frame(frame);
        let changes = self.history.push(picture)?;
        let parts = qa::parts(frame);
        let edges = parts
            .iter()
            .filter_map(|(&id, p)| p.touches_edge.then_some(id))
            .collect::<Vec<_>>();
        writeln!(
            self.file,
            "{}",
            json!({"frame":index,"metrics":picture.measure(),"changes":changes,"parts":parts,"edge_ids":edges})
        )?;
        self.count += 1;
        Ok(())
    }
    pub fn finish(mut self) -> Result<()> {
        writeln!(
            self.file,
            "{}",
            json!({"count":self.count,"seam":self.history.seam()})
        )?;
        self.file.flush()?;
        self.file.persist_noclobber(self.path)?;
        Ok(())
    }
}

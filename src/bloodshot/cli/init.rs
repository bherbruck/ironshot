//! Build an editable Bloodshot v1 timeline from local media in argument order.

use super::{ops::revision, parent, relative_base};
use anyhow::{Context, Result, bail, ensure};
use ironshot::animation::FrameRate;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, clap::Args)]
pub(crate) struct Options {
    /// Local movies, audio, stills, child project JSON or quoted frame patterns.
    #[arg(value_name = "INPUT")]
    inputs: Vec<PathBuf>,
    /// Output v1 project. Paths in the document are relative to its directory.
    #[arg(short = 'o', long = "out", visible_alias = "output")]
    output: PathBuf,
    /// Take missing canvas and clock settings from the first video.
    #[arg(long)]
    match_source: bool,
    /// Editing frame rate as FPS or NUM/DEN (default 60).
    #[arg(long,value_parser=parse_rate)]
    rate: Option<FrameRate>,
    /// Numbered image sequence rate (default project rate).
    #[arg(long,value_parser=parse_rate)]
    source_rate: Option<FrameRate>,
    /// Even canvas dimensions in pixels, e.g. 1920x1080.
    #[arg(long,value_parser=parse_size,value_name="WxH")]
    size: Option<[u32; 2]>,
    /// Duration of each still in project frames (default three seconds).
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..=1_000_000))]
    still_frames: Option<u32>,
    /// Register sources without placing any clips.
    #[arg(long)]
    bin_only: bool,
    /// Advance one source picture per project frame.
    #[arg(long)]
    picture_clock: bool,
    /// Include the last partial frame of a moving picture source.
    #[arg(long)]
    include_tail: bool,
    /// Atomically replace an existing output file, excluding inputs and symlinks.
    #[arg(long)]
    replace: bool,
}

fn parse_rate(text: &str) -> Result<FrameRate> {
    if text.contains('.') {
        let value = Span::decimal(text).context("invalid decimal rate")?;
        return Ok(FrameRate::new(
            value.ticks.try_into()?,
            value.scale.try_into()?,
        )?);
    }
    let (n, d) = text.split_once('/').unwrap_or((text, "1"));
    Ok(FrameRate::new(n.parse()?, d.parse()?)?)
}

fn parse_size(text: &str) -> Result<[u32; 2]> {
    let (w, h) = text.split_once(['x', 'X']).context("expected WxH")?;
    canvas([w.parse()?, h.parse()?])
}

fn canvas(size: [u32; 2]) -> Result<[u32; 2]> {
    ensure!(
        size.into_iter()
            .all(|n| (16..=7680).contains(&n) && n % 2 == 0)
            && u64::from(size[0]) * u64::from(size[1]) <= 33_554_432,
        "expected even dimensions in 16..7680 within the 32-megapixel limit"
    );
    Ok(size)
}

// Preserve stream ticks until the final project-frame rounding operation.
#[derive(Clone, Copy, Debug)]
struct Span {
    ticks: u64,
    scale: u64,
}

impl Span {
    fn pictures(n: u32, fps: FrameRate) -> Self {
        Self {
            ticks: u64::from(n) * u64::from(fps.denominator()),
            scale: u64::from(fps.numerator()),
        }
    }

    fn frames(self, rate: FrameRate, tail: bool) -> Result<u32> {
        let ticks = u128::from(self.ticks) * u128::from(rate.numerator());
        let scale = u128::from(self.scale) * u128::from(rate.denominator());
        let count = if tail {
            ticks.div_ceil(scale)
        } else {
            ticks / scale
        };
        ensure!(count > 0, "source shorter than one project frame");
        count
            .try_into()
            .context("source duration exceeds frame range")
    }

    fn decimal(text: &str) -> Option<Self> {
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        let scale = 10u64.checked_pow(fraction.len().try_into().ok()?)?;
        let ticks = format!("{whole}{fraction}").parse().ok()?;
        (ticks > 0).then_some(Self { ticks, scale })
    }

    fn timestamp(text: &str) -> Option<Self> {
        // Matroska frequently records durations in per-stream tags while
        // the container time includes a longer audio track.
        let (hours, rest) = text.split_once(':')?;
        let (minutes, seconds) = rest.split_once(':')?;
        let minutes = hours
            .parse::<u64>()
            .ok()?
            .checked_mul(60)?
            .checked_add(minutes.parse().ok()?)?;
        let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
        let seconds = minutes.checked_mul(60)?.checked_add(whole.parse().ok()?)?;
        Self::decimal(&format!("{seconds}.{fraction}"))
    }

    fn probe(stream: &Value, container: &Value) -> Option<Self> {
        if let Some(ticks) = stream["duration_ts"].as_u64().filter(|&n| n > 0)
            && let Some((n, d)) = stream["time_base"].as_str().and_then(|s| s.split_once('/'))
            && let (Ok(n), Ok(scale)) = (n.parse::<u64>(), d.parse::<u64>())
            && n > 0
            && scale > 0
        {
            return Some(Self {
                ticks: ticks.checked_mul(n)?,
                scale,
            });
        }
        stream["duration"]
            .as_str()
            .and_then(Self::decimal)
            .or_else(|| {
                stream["tags"]["DURATION"]
                    .as_str()
                    .and_then(Self::timestamp)
            })
            .or_else(|| container["duration"].as_str().and_then(Self::decimal))
    }
}

#[derive(Debug)]
struct Video {
    dimensions: [u32; 2],
    rotation: i32,
    sar: (u32, u32),
    rate: Option<FrameRate>,
    count: Option<u32>,
}

impl Video {
    fn from_stream(s: &Value) -> Result<Self> {
        let rotation = s["side_data_list"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|row| row["rotation"].as_i64())
            .or_else(|| s["tags"]["rotate"].as_str()?.parse().ok())
            .unwrap_or(0);
        let sar = s["sample_aspect_ratio"]
            .as_str()
            .and_then(|text| {
                let (n, d) = text.split_once(':')?;
                Some((n.parse().ok()?, d.parse().ok()?))
            })
            .filter(|&(n, d)| n > 0 && d > 0)
            .unwrap_or((1, 1));
        let count = ["nb_read_frames", "nb_frames"]
            .iter()
            .find_map(|&k| s[k].as_str()?.parse().ok())
            .filter(|&n| n > 0);
        let rate = ["avg_frame_rate", "r_frame_rate"]
            .iter()
            .find_map(|&k| parse_rate(s[k].as_str()?).ok());
        Ok(Self {
            dimensions: [
                serde_json::from_value(s["width"].clone())?,
                serde_json::from_value(s["height"].clone())?,
            ],
            rotation: rotation.try_into()?,
            sar,
            rate,
            count,
        })
    }

    // Expand the shorter pixel aspect axis before display rotation.
    fn display_size(&self) -> Result<[u32; 2]> {
        ensure!(
            self.rotation % 90 == 0,
            "--match-source requires quarter turns, supply --size"
        );
        let [mut w, mut h] = self.dimensions;
        let (n, d) = self.sar;
        let scale = |x: u32, a: u32, b: u32| {
            u32::try_from((u64::from(x) * u64::from(a) + u64::from(b) / 2) / u64::from(b))
        };
        if n > d {
            w = scale(w, n, d)?;
        } else if d > n {
            h = scale(h, d, n)?;
        }
        if self.rotation % 180 != 0 {
            std::mem::swap(&mut w, &mut h);
        }
        canvas([w, h]).context("invalid --match-source display size, supply --size")
    }
}

#[derive(Debug)]
enum Kind {
    Still,
    Sequence(u32),
    Comp(std::time::Duration),
    Stream {
        video: Option<Video>,
        span: Option<Span>,
    },
}

fn probe(path: &Path, count: bool) -> Result<Kind> {
    let mut command = Command::new("ffprobe");
    if count {
        command.arg("-count_frames");
    }
    let fields = concat!(
        "stream=codec_type,width,height,sample_aspect_ratio,duration,duration_ts,",
        "time_base,nb_read_frames,nb_frames,r_frame_rate,avg_frame_rate:",
        "stream_disposition=attached_pic:stream_tags=rotate,DURATION:",
        "stream_side_data=rotation:format=duration"
    );
    let output = command
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-show_entries",
            fields,
            "-of",
            "json",
            "-i",
        ])
        .arg(path)
        .output()
        .context("ffprobe is required for audio and video")?;
    ensure!(
        output.status.success(),
        "ffprobe failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let info: Value = serde_json::from_slice(&output.stdout)?;
    let streams = info["streams"].as_array().context("no media streams")?;
    let picture = streams
        .iter()
        .find(|v| v["codec_type"] == "video" && v["disposition"]["attached_pic"] != 1);
    let source = picture
        .or_else(|| streams.iter().find(|v| v["codec_type"] == "audio"))
        .context("no video or audio stream")?;
    let video = picture.map(Video::from_stream).transpose()?;
    let span = Span::probe(source, &info["format"]).or_else(|| {
        let movie = video.as_ref()?;
        Some(Span::pictures(movie.count?, movie.rate?))
    });
    Ok(Kind::Stream { video, span })
}

fn dimensions(path: &Path) -> Result<[u32; 2]> {
    let (w, h) = if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exr"))
    {
        let metadata = exr::prelude::MetaData::read_from_file(path, false)?;
        let size = metadata.headers.first().context("empty EXR")?.layer_size;
        (size.width().try_into()?, size.height().try_into()?)
    } else {
        image::image_dimensions(path)?
    };
    ensure!(
        (1..=8192).contains(&w) && (1..=8192).contains(&h) && w * h <= 33_554_432,
        "invalid plate dimensions {w}x{h}"
    );
    Ok([w, h])
}

fn portable(path: &Path, base: &Path) -> Result<String> {
    let link = relative_base(path, base);
    let text = link.to_str().context("expected a UTF-8 media path")?;
    Ok(if cfg!(windows) {
        text.strip_prefix(r"\\?\")
            .unwrap_or(text)
            .replace('\\', "/")
    } else {
        text.to_owned()
    })
}

struct Source {
    media: Value,
    kind: Kind,
}

struct Destination {
    base: PathBuf,
    path: PathBuf,
}

impl Destination {
    fn new(path: &Path, replace: bool) -> Result<Self> {
        if let Ok(meta) = path.symlink_metadata() {
            ensure!(
                meta.is_file() && !meta.is_symlink(),
                "refusing to replace a directory or symlink"
            );
            ensure!(replace, "output exists, use --replace explicitly");
        }
        fs::create_dir_all(parent(path))?;
        let base = parent(path).canonicalize()?;
        let path = base.join(path.file_name().context("expected an output filename")?);
        Ok(Self { base, path })
    }

    fn protect(&self, source: &Path) -> Result<()> {
        ensure!(
            source != self.path
                && !(cfg!(windows)
                    && source
                        .as_os_str()
                        .eq_ignore_ascii_case(self.path.as_os_str())),
            "refusing to replace input {}",
            source.display()
        );
        Ok(())
    }

    fn write(&self, doc: &Value, replace: bool) -> Result<()> {
        let mut stage = tempfile::NamedTempFile::new_in(&self.base)?;
        {
            let mut writer = BufWriter::new(&mut stage);
            serde_json::to_writer_pretty(&mut writer, doc)?;
            writeln!(writer)?;
            writer.flush()?;
        }
        ensure!(
            stage.as_file().metadata()?.len() <= 16 * 1024 * 1024,
            "project exceeds 16 MiB"
        );
        if replace {
            if let Ok(meta) = self.path.symlink_metadata() {
                ensure!(
                    meta.is_file() && !meta.is_symlink(),
                    "refusing to replace a directory or symlink"
                );
                stage.as_file().set_permissions(meta.permissions())?;
            }
            stage.persist(&self.path)?;
        } else {
            stage.persist_noclobber(&self.path)?;
        }
        Ok(())
    }
}

/// Match one numeric field in the basename only. Reformatting the number
/// excludes near misses, such as f_7.png alongside f_0007.png.
struct Pattern<'a> {
    before: &'a str,
    after: &'a str,
    width: usize,
}

impl<'a> Pattern<'a> {
    fn parse(name: &'a str) -> Result<Self> {
        let i = name
            .find(['#', '%'])
            .context("missing file or sequence placeholder")?;
        let (before, code) = name.split_at(i);
        let (width, after) = if let Some(rest) = code.strip_prefix('%') {
            let (digits, after) = rest.split_once('d').context("expected %d or %0Nd")?;
            let width = if digits.is_empty() {
                1
            } else {
                digits.strip_prefix('0').context("expected %0Nd")?.parse()?
            };
            (width, after)
        } else {
            let after = code.trim_start_matches('#');
            (code.len() - after.len(), after)
        };
        ensure!(
            (1..=12).contains(&width) && !after.contains(['%', '#']),
            "expected one sequence placeholder of width 1..12"
        );
        Ok(Self {
            before,
            after,
            width,
        })
    }

    fn matches(&self, name: &str) -> Option<(i32, bool)> {
        let raw = name.strip_prefix(self.before)?.strip_suffix(self.after)?;
        let index = raw.parse::<i32>().ok()?;
        let width = self.width;
        let native = format!("{index:0width$}");
        if raw == native {
            return Some((index, false));
        }
        // Some exporters count digits independently of the sign. Store
        // these filenames explicitly to avoid changing the padding later.
        (index < 0 && raw == format!("-{:0width$}", index.unsigned_abs())).then_some((index, true))
    }
}

impl Destination {
    fn sequence(&self, path: &Path, exr: bool) -> Result<Source> {
        let dir = parent(path).canonicalize()?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("expected UTF-8 sequence pattern")?;
        let pattern = Pattern::parse(name)?;
        let link = portable(&dir.join(name), &self.base)?;
        let mut explicit = parent(Path::new(&link))
            .to_string_lossy()
            .contains(['%', '#']);
        let mut frames = BTreeMap::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let Some((index, outside)) =
                entry.file_name().to_str().and_then(|s| pattern.matches(s))
            else {
                continue;
            };
            explicit |= outside;
            ensure!(
                frames.insert(index, entry.path()).is_none(),
                "multiple files for frame {index}"
            );
            ensure!(frames.len() <= 100_000, "too many frames in sequence");
        }
        let (&first, start) = frames
            .first_key_value()
            .context("no matching sequence frames")?;
        let count = frames.len() as u32;
        let size = dimensions(start)?;
        let mut files = Vec::new();
        for (offset, (&index, file)) in frames.iter().enumerate() {
            let expected = i64::from(first) + offset as i64;
            ensure!(
                i64::from(index) == expected,
                "missing sequence frame {expected}"
            );
            self.protect(&file.canonicalize()?)?;
            if offset != 0 {
                ensure!(
                    dimensions(file).with_context(|| format!("reading frame {index}"))? == size,
                    "image size changed at frame {index}"
                );
            }
            if explicit {
                files.push(portable(file, &self.base)?);
            }
        }
        let kind = if exr {
            "exr_sequence"
        } else {
            "image_sequence"
        };
        let mut media = json!({"type":kind,"frame_origin":first});
        if explicit {
            media["files"] = json!(files);
        } else {
            media["pattern"] = json!(link);
            media["count"] = json!(count);
        }
        Ok(Source {
            media,
            kind: Kind::Sequence(count),
        })
    }

    fn read(&self, path: &Path, count: bool) -> Result<Source> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !path.is_file() && matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "exr") {
            return self.sequence(path, ext == "exr");
        }
        let path = path.canonicalize()?;
        self.protect(&path)?;
        ensure!(path.is_file(), "expected a file");
        let link = portable(&path, &self.base)?;
        let mut media = json!(link);
        let kind = match ext.as_str() {
            "png" | "jpg" | "jpeg" | "hdr" | "exr" => {
                dimensions(&path)?;
                Kind::Still
            }
            "json" => {
                media = json!({"type":"comp","path":link});
                let (mut film, source, _) =
                    super::super::media::composition("child", media.clone(), &self.base)?;
                // A child may itself depend on an input being replaced.
                super::visit_files(&mut film, |name, _| {
                    let file = self.base.join(name.as_str().context("invalid child path")?);
                    self.protect(&file.canonicalize()?)
                })?;
                let (fps, length) = source.sequence.context("missing child frame count")?;
                Kind::Comp(fps.time(length.try_into()?))
            }
            "mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi" | "gif" | "wav" | "mp3" | "flac"
            | "m4a" | "aac" | "ogg" | "opus" => probe(&path, count)?,
            _ => bail!("unsupported input type {ext}"),
        };
        Ok(Source { media, kind })
    }
}

impl Options {
    fn settings(&self, sources: &[Source]) -> Result<(FrameRate, [u32; 2])> {
        let mut rate = self.rate;
        let mut size = self.size;
        if self.match_source {
            let video = sources
                .iter()
                .find_map(|s| match &s.kind {
                    Kind::Stream { video, .. } => video.as_ref(),
                    _ => None,
                })
                .context("--match-source requires a video file")?;
            if rate.is_none() {
                rate = Some(
                    video
                        .rate
                        .context("invalid --match-source clock, supply --rate")?,
                );
            }
            if size.is_none() {
                size = Some(video.display_size()?);
            }
        }
        Ok((
            rate.unwrap_or(FrameRate::new(60, 1)?),
            size.unwrap_or([1920, 1080]),
        ))
    }

    fn duration(&self, kind: &Kind, rate: FrameRate) -> Result<u32> {
        match kind {
            Kind::Still => Ok(self
                .still_frames
                .unwrap_or_else(|| (3. * rate.as_f64()).round() as u32)),
            Kind::Comp(duration) => rate
                .frames_for(*duration)
                .try_into()
                .context("child duration exceeds frame range"),
            Kind::Sequence(n) if self.picture_clock => Ok(*n),
            Kind::Sequence(n) => {
                Span::pictures(*n, self.source_rate.unwrap_or(rate)).frames(rate, self.include_tail)
            }
            Kind::Stream {
                video: Some(video), ..
            } if self.picture_clock => video
                .count
                .context("ffprobe could not count movie pictures"),
            Kind::Stream { span, video } => span
                .context("missing media duration")?
                .frames(rate, self.include_tail && video.is_some()),
        }
    }

    pub fn run(self) -> Result<()> {
        let out = Destination::new(&self.output, self.replace)?;
        // Resolve the first movie before assigning a default source clock
        // to sequences that may precede it in the command line.
        let sources = self
            .inputs
            .iter()
            .map(|path| {
                out.read(path, self.picture_clock && !self.bin_only)
                    .with_context(|| format!("reading {}", path.display()))
            })
            .collect::<Result<Vec<_>>>()?;
        let (rate, size) = self.settings(&sources)?;
        let mut timeline = 0u32;
        let mut media = BTreeMap::new();
        let mut clips = Vec::new();
        for (index, mut source) in sources.into_iter().enumerate() {
            let n = index + 1;
            let name = format!("src{n}");
            if matches!(source.kind, Kind::Sequence(_)) {
                source.media["rate"] = json!(self.source_rate.unwrap_or(rate).to_string());
            }
            media.insert(name.clone(), source.media);
            if self.bin_only {
                continue;
            }
            let count = self
                .duration(&source.kind, rate)
                .with_context(|| format!("placing {name}"))?;
            let mut clip = json!({"id":format!("clip{n}"),"src":name,"track":0,"at":timeline,"in":0,"duration":count});
            if matches!(source.kind, Kind::Comp(_)) {
                clip["audio"] = json!(false);
            }
            if self.picture_clock
                && matches!(
                    source.kind,
                    Kind::Sequence(_) | Kind::Stream { video: Some(_), .. }
                )
            {
                clip["clock"] = json!("pictures");
            }
            clips.push(clip);
            timeline = timeline
                .checked_add(count)
                .context("timeline length overflow")?;
            ensure!(timeline <= 1_000_000, "project exceeds one million frames");
        }
        let doc =
            json!({"version":1,"size":size,"rate":rate.to_string(),"media":media,"clips":clips});
        // Validate with the same importer used by render before publishing.
        let mut fields = doc.clone();
        fields.as_object_mut().unwrap().remove("size");
        let parsed: super::super::Document = serde_json::from_value(fields)?;
        parsed.compile(&out.path, size, false)?;
        let report = json!({
            "ok":true,
            "revision":revision(&doc),
            "frames":timeline,
            "rate":rate.to_string(),
            "size":size,
            "clips":clips.len(),
            "markers":{},
            "out":out.path,
            "project":doc
        });
        out.write(&doc, self.replace)?;
        println!("{report}");
        Ok(())
    }
}

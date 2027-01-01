use super::*;
use std::process::Command;

/// Normalize only the working copy. Editable v1 documents retain their
/// original choice of a project event map or inline sequence metadata.
pub(super) fn merge_events(
    media: &mut BTreeMap<String, Value>,
    events: &mut BTreeMap<String, Value>,
) -> Result<()> {
    for id in events.keys() {
        identifier(id).context("events")?;
        ensure!(media.contains_key(id), "events.{id}: unknown media ID");
    }
    for (id, spec) in media {
        let Some(items) = spec.as_object_mut().and_then(|obj| obj.remove("events")) else {
            continue;
        };
        ensure!(
            matches!(
                spec["type"].as_str(),
                Some("image_sequence" | "exr_sequence")
            ),
            "media.{id}.events: inline events require an image or EXR sequence"
        );
        ensure!(
            !events.contains_key(id),
            "events.{id}: events are defined both inline and in the project events map"
        );
        events.insert(id.clone(), items);
    }
    Ok(())
}

/// Validate against source picture counts, independently of timeline
/// duration and frame numbering. A reused source stores its events once.
pub(super) fn compile_events(
    events: BTreeMap<String, Value>,
    sources: &BTreeMap<String, Asset>,
) -> Result<serde_json::Map<String, Value>> {
    events
        .into_iter()
        .map(|(id, items)| {
            let source = sources.get(&id);
            let count = source.and_then(Asset::picture_count);
            ironshot::events::validate(&items, count).with_context(|| format!("events.{id}"))?;
            let mut record = json!({"frame_origin":source.map_or(0, |asset| asset.frame_origin)});
            record["events"] = items;
            Ok((id, record))
        })
        .collect()
}

/// Resolve a live child once. Conversion embeds its editable timeline
/// and rebases its media to the parent, preserving the child's own clock.
pub(super) fn composition(id: &str, spec: Value, base: &Path) -> Result<(Value, Asset, u64)> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Link {
        r#type: String,
        path: String,
    }
    let link: Link = serde_json::from_value(spec)?;
    ensure!(link.r#type == "comp", "expected a composition");
    let path = local(base, &link.path)?;
    ensure!(
        path.metadata()?.len() <= 16 * 1024 * 1024,
        "child JSON exceeds 16 MiB"
    );
    let child = prepare_inner(&path, &[], true)?;
    let [w, h] = child.size.context("child needs a size")?;
    let mut film = child.film;
    film["size"] = json!([w, h]);
    if let Some((samples, angle)) = child.shutter {
        film["shutter_samples"] = json!(samples);
        film["shutter_deg"] = json!(angle);
    }
    if !child.markers.is_empty() {
        film["markers"] = json!(child.markers);
    }
    // Sound is authored in the parent, but preserve transparent tails.
    film.as_object_mut().unwrap().remove("sound");
    cli::rebase(
        &mut film,
        Path::new(&link.path).parent().unwrap_or(Path::new("")),
    )?;
    let [n, d] = serde_json::from_value::<[u32; 2]>(film["rate"].clone())?;
    let end = film["tracks"]
        .as_array()
        .context("child tracks")?
        .iter()
        .filter_map(|track| track.as_array()?.last()?["end"].as_u64())
        .max()
        .context("empty child")?;
    Ok((
        film,
        Asset {
            span: None,
            frame_origin: 0,
            video_frames: None,
            visual: Some(json!({"composition":id,"plate_rate":[n,d]})),
            audio: None,
            sequence: Some((FrameRate::new(n, d)?, end.try_into()?)),
            pictures: None,
            animated: true,
        },
        u64::from(w) * u64::from(h),
    ))
}

pub(super) struct Asset {
    pub span: Option<span::Span>,
    frame_origin: i32,
    video_frames: Option<u32>,
    pub pictures: Option<Vec<u64>>,
    pub visual: Option<Value>,
    pub audio: Option<String>,
    pub sequence: Option<(FrameRate, usize)>,
    pub animated: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Solid {
    color: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sequence {
    rate: Value,
    files: Option<Vec<String>>,
    pattern: Option<String>,
    #[serde(default)]
    frame_origin: i32,
    count: Option<u32>,
}
fn local(base: &Path, file: &str) -> Result<std::path::PathBuf> {
    let path = base.join(file);
    ensure!(
        !file.contains("://")
            && !file.starts_with("//")
            && !file.starts_with(r"\\")
            && path.is_file(),
        "missing or non-local media {file}"
    );
    Ok(path)
}
fn expand(pattern: &str, origin: i32, count: u32) -> Result<Vec<String>> {
    ensure!(
        (1..=100_000).contains(&count),
        "sequence count must be in 1..100000"
    );
    let start = pattern
        .find(['#', '%'])
        .context("missing sequence number")?;
    let (prefix, rest) = pattern.split_at(start);
    let (width, suffix) = if let Some(code) = rest.strip_prefix('%') {
        let (width, suffix) = code.split_once('d').context("expected %d or %04d")?;
        (
            if width.is_empty() {
                1
            } else {
                width.strip_prefix('0').context("expected %0Nd")?.parse()?
            },
            suffix,
        )
    } else {
        let suffix = rest.trim_start_matches('#');
        (rest.len() - suffix.len(), suffix)
    };
    ensure!(
        (1..=12).contains(&width) && !suffix.contains(['#', '%']),
        "invalid sequence pattern"
    );
    Ok((0..count)
        .map(|index| {
            let number = i64::from(origin) + i64::from(index);
            format!("{prefix}{number:0width$}{suffix}")
        })
        .collect())
}
fn color(text: &str) -> Result<Value> {
    let hex = text
        .strip_prefix('#')
        .context("expected #RRGGBB or #RRGGBBAA")?;
    ensure!(
        matches!(hex.len(), 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid solid color"
    );
    let mut rgba = [255; 4];
    for (i, c) in rgba.iter_mut().take(hex.len() / 2).enumerate() {
        *c = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)?;
    }
    let [r, g, b, a] = rgba;
    Ok(json!({"solid":ironshot::shading::srgb([r,g,b]).extend(f32::from(a)/255.).to_array()}))
}
impl Asset {
    fn picture_count(&self) -> Option<u32> {
        self.sequence
            .map(|(_, count)| count)
            .or_else(|| self.pictures.as_ref().map(Vec::len))
            .and_then(|count| u32::try_from(count).ok())
            .or(self.video_frames)
    }

    pub fn read(mut spec: Value, base: &Path) -> Result<Self> {
        let mut asset = Self {
            span: None,
            frame_origin: 0,
            video_frames: None,
            pictures: None,
            visual: None,
            audio: None,
            animated: false,
            sequence: None,
        };
        if let Some(name) = spec.as_str() {
            let path = local(base, name)?;
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            ensure!(
                !name.contains('#'),
                "use an explicit sequence for numbered files"
            );
            match ext.as_str() {
                "png" | "jpg" | "jpeg" | "exr" | "hdr" => {
                    asset.visual = Some(json!({"plate":name}))
                }
                "mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi" | "gif" | "wav" | "mp3" | "flac"
                | "m4a" | "aac" | "ogg" | "opus" => {
                    let output = Command::new("ffprobe")
                        .args([
                            "-v",
                            "error",
                            "-protocol_whitelist",
                            "file,pipe",
                            "-show_entries",
                            "stream=codec_type,duration,duration_ts,time_base,nb_frames:stream_tags=DURATION:stream_disposition=attached_pic:format=duration",
                            "-of",
                            "json",
                            "-i",
                        ])
                        .arg(path)
                        .output()
                        .context("ffprobe required for video and audio")?;
                    ensure!(output.status.success(), "cannot probe {name}");
                    let probe: Value = serde_json::from_slice(&output.stdout)?;
                    for stream in probe["streams"].as_array().context("no streams")? {
                        if stream["codec_type"] == "video"
                            && asset.visual.is_none()
                            && stream["disposition"]["attached_pic"] != 1
                        {
                            asset.span = span::Span::probe(stream, &probe["format"]);
                            // FFprobe usually encodes nb_frames as a decimal
                            // string. Do not infer missing counts from FPS.
                            asset.video_frames = match &stream["nb_frames"] {
                                Value::String(n) => n.parse().ok(),
                                n => n.as_u64().and_then(|v| u32::try_from(v).ok()),
                            };
                            asset.visual = Some(json!({"plate":name}));
                            asset.animated = true;
                        }
                        if stream["codec_type"] == "audio" {
                            if !asset.animated && asset.audio.is_none() {
                                asset.span = span::Span::probe(stream, &probe["format"]);
                            }
                            asset.audio = Some(name.to_owned());
                        }
                    }
                    ensure!(
                        asset.visual.is_some() || asset.audio.is_some(),
                        "no usable streams"
                    );
                }
                _ => bail!("unsupported file type {ext}"),
            }
            return Ok(asset);
        }
        if matches!(spec["type"].as_str(), Some("text" | "gradient" | "path"))
            || (spec["type"] == "solid"
                && (spec.get("radius").is_some() || spec.get("alpha").is_some()))
        {
            asset.visual = Some(json!({"generator":spec}));
            asset.animated = true;
            return Ok(asset);
        }
        let kind = spec
            .as_object_mut()
            .context("expected media object")?
            .remove("type")
            .context("missing media type")?;
        match kind.as_str() {
            Some("solid") => {
                let solid: Solid = serde_json::from_value(spec)?;
                asset.visual = Some(color(solid.color.as_deref().unwrap_or("#FFFFFF"))?);
            }
            Some("exr_sequence" | "image_sequence") => {
                let seq: Sequence = serde_json::from_value(spec)?;
                let fps = rate(&seq.rate)?;
                let names = match (seq.files, seq.pattern, seq.count) {
                    (Some(files), None, None) => files,
                    (None, Some(pattern), Some(n)) => expand(&pattern, seq.frame_origin, n)?,
                    _ => bail!("expected files or pattern with count"),
                };
                ensure!(
                    (1..=100_000).contains(&names.len()),
                    "invalid sequence length"
                );
                let last = i64::from(seq.frame_origin) + names.len() as i64 - 1;
                ensure!(
                    seq.frame_origin >= -1_000_000_000 && last <= 1_000_000_000,
                    "sequence frame numbers must lie within ±1000000000"
                );
                asset.frame_origin = seq.frame_origin;
                for name in &names {
                    let path = local(base, name)?;
                    let ext = path
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    ensure!(
                        if kind == "exr_sequence" {
                            ext == "exr"
                        } else {
                            matches!(ext.as_str(), "png" | "jpg" | "jpeg")
                        },
                        "wrong sequence file type {ext}"
                    );
                }
                asset.sequence = Some((fps, names.len()));
                asset.visual = Some(
                    json!({"plate_files":names,"plate_rate":[fps.numerator(),fps.denominator()]}),
                );
                asset.animated = true;
            }
            _ => bail!("unsupported media type {kind}"),
        }
        Ok(asset)
    }
}

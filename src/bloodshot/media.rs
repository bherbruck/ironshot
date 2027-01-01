use super::*;
use std::process::Command;

pub(super) struct Asset {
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
    pub fn read(mut spec: Value, base: &Path) -> Result<Self> {
        let mut asset = Self {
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
                            "stream=codec_type:stream_disposition=attached_pic",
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
                            && stream["disposition"]["attached_pic"] != 1
                        {
                            asset.visual = Some(json!({"plate":name}));
                            asset.animated = true;
                        }
                        if stream["codec_type"] == "audio" {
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

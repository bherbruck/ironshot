//! The source and tracking clocks operate on absolute timeline frames.
//! Preserve rational positions until the single conversion to local PTS.
mod movie;
pub(crate) use movie::Index as MovieIndex;
#[cfg(test)]
mod tests;

use crate::{
    bloodshot::{fraction, media::Asset, rate},
    plate::{
        Clock,
        pin::{Binding, PinSample},
        ramp::Ramp,
    },
};
use anyhow::{Context, Result, bail, ensure};
use ironshot::animation::FrameRate;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Source {
    pub size: [u32; 2],
    pub frame_origin: i64,
    pub events: Vec<Value>,
    pub count: Option<u32>,
    pub composition: Option<PathBuf>,
    pub speed_sign: i64,
    at: i64,
    length: u32,
    mapping: Clock,
    ramp: Option<Ramp>,
    timeline: Timeline,
    pin: Option<Binding>,
}

enum Timeline {
    Fixed,
    Composition(FrameRate),
    // EXR takes use source ordinals, image sequences use their PTS grid.
    Sequence { rate: FrameRate, exr: bool },
    Movie(movie::Index),
}

fn local(base: &Path, name: &str) -> Result<PathBuf> {
    ensure!(
        !name.contains("://") && !name.starts_with("//") && !name.starts_with(r"\\"),
        "expected a local media path"
    );
    let path = base.join(name);
    ensure!(path.is_file(), "missing media {name}");
    Ok(path)
}

fn read_json(path: &Path, limit: u64) -> Result<Value> {
    ensure!(
        path.metadata()?.len() <= limit,
        "{} is too large",
        path.display()
    );
    serde_json::from_slice(&fs::read(path)?).with_context(|| format!("reading {}", path.display()))
}

impl Source {
    pub fn from_film(doc: &Value, base: &Path, clip: &Value, film: &Value) -> Result<Self> {
        let mut source = Self::media(doc, base, clip)?;
        if !clip["pin"].is_null() {
            // Compilation keeps every pinned clip in (track, start) order.
            // Counting only pins skips audio-only clips and empty tracks.
            let order = |c: &Value| (c["track"].as_u64(), c["at"].as_u64());
            let index = doc["clips"]
                .as_array()
                .context("missing clips")?
                .iter()
                .filter(|c| !c["pin"].is_null() && order(c) < order(clip))
                .count();
            let layer = film["tracks"]
                .as_array()
                .context("missing film tracks")?
                .iter()
                .filter_map(Value::as_array)
                .flatten()
                .filter(|layer| layer.get("pin").is_some())
                .nth(index)
                .context("missing compiled pin")?;
            ensure!(
                layer["start"] == source.at,
                "compiled pin start does not match clip"
            );
            let canvas = serde_json::from_value(doc["size"].clone())?;
            source.pin = Some(Binding::new(&layer["pin"], source.length, canvas)?);
        }
        Ok(source)
    }

    fn media(doc: &Value, base: &Path, clip: &Value) -> Result<Self> {
        let fps = rate(&doc["rate"])?;
        let id = clip["src"].as_str().context("missing clip media ID")?;
        let spec = doc["media"].get(id).context("unknown clip media")?;
        ensure!(
            clip["video"] != false && spec["type"] != "adjustment",
            "expected a visual layer"
        );
        let speed = clip
            .get("speed")
            .map(fraction)
            .transpose()?
            .unwrap_or((1, 1));
        let by_picture = match clip["clock"].as_str().unwrap_or("time") {
            "time" => false,
            "pictures" => true,
            _ => bail!("invalid source clock"),
        };
        let first = clip
            .get("in")
            .map(|v| serde_json::from_value::<u32>(v.clone()))
            .transpose()?
            .unwrap_or(0);
        let mapping = Clock {
            first,
            speed,
            pictures: by_picture,
            rate: [fps.numerator(), fps.denominator()],
        };
        let length = serde_json::from_value::<u32>(clip["duration"].clone())?;
        let at = clip["at"].as_i64().context("expected clip start")?;
        ensure!(
            at >= 0 && length > 0 && at.checked_add(i64::from(length)).is_some(),
            "invalid clip span"
        );
        let inline = spec.get("events");
        let mapped = doc["events"].get(id);
        ensure!(
            inline.is_none() || mapped.is_none(),
            "events are defined twice for {id}"
        );
        let events = inline
            .or(mapped)
            .map(|v| v.as_array().cloned().context("expected events array"))
            .transpose()?
            .unwrap_or_default();
        let mut size: [u32; 2] = serde_json::from_value(doc["size"].clone())?;
        let mut count = None;
        let mut composition = None;
        let frame_origin = spec["frame_origin"].as_i64().unwrap_or(0);
        let timeline = if let Some(file) = spec.as_str() {
            let path = local(base, file)?;
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "exr" | "hdr" | "bmp" | "webp" | "tif" | "tiff"
            ) {
                size = movie::dimensions(&path)?;
                Timeline::Fixed
            } else {
                let movie = movie::Index::probe(&path, fps)?;
                size = movie.size;
                count = Some(movie.starts.len().try_into()?);
                Timeline::Movie(movie)
            }
        } else {
            match spec["type"].as_str() {
                Some("comp") => {
                    let path = local(
                        base,
                        spec["path"].as_str().context("missing composition path")?,
                    )?;
                    let child = read_json(&path, 16 << 20)?;
                    size = serde_json::from_value(child["size"].clone())?;
                    composition = Some(path);
                    Timeline::Composition(rate(&child["rate"])?)
                }
                Some("image_sequence" | "exr_sequence") => {
                    let mut seq = spec.clone();
                    let obj = seq.as_object_mut().unwrap();
                    obj.remove("events");
                    if seq["rate"].is_null() || seq["rate"] == "0/1" {
                        seq["rate"] = doc["rate"].clone();
                    }
                    let asset = Asset::read(seq, base)?;
                    let (rate, n) = asset.sequence.context("missing sequence clock")?;
                    let visual = asset.visual.context("missing pictures")?;
                    let file = visual["plate_files"][0]
                        .as_str()
                        .context("empty sequence")?;
                    size = movie::dimensions(&local(base, file)?)?;
                    count = Some(n.try_into()?);
                    Timeline::Sequence {
                        rate,
                        exr: spec["type"] == "exr_sequence",
                    }
                }
                Some("solid" | "text" | "gradient" | "path") => Timeline::Fixed,
                _ => bail!("expected visual media"),
            }
        };
        ensure!(!size.contains(&0), "invalid media dimensions");
        if by_picture {
            ensure!(
                count.is_some() && speed.0 == i64::from(speed.1),
                "picture clock requires a movie or sequence at speed 1"
            );
        }
        let ramp = if let Some(spec) = clip.get("ramp") {
            ensure!(
                !by_picture && clip.get("speed").is_none(),
                "ramp requires a time clock without speed"
            );
            let ramp = Ramp::new(spec.clone(), fps, first, length)?;
            ramp.check_source(u64::from(count.context("ramp needs moving pictures")?))?;
            Some(ramp)
        } else {
            None
        };
        Ok(Self {
            size,
            frame_origin,
            events,
            count,
            composition,
            speed_sign: speed.0.signum(),
            at,
            length,
            mapping,
            ramp,
            timeline,
            pin: None,
        })
    }

    fn delta(&self, frame: i64) -> Result<u32> {
        frame
            .checked_sub(self.at)
            .and_then(|d| u32::try_from(d).ok())
            .filter(|&d| d < self.length)
            .context("frame outside clip")
    }

    pub fn comp_frame(&self, frame: i64) -> Result<i64> {
        let Timeline::Composition(fps) = &self.timeline else {
            bail!("expected a composition")
        };
        Ok(fps
            .frame_at(self.mapping.time(self.delta(frame)?)?)
            .try_into()?)
    }

    pub fn picture(&self, frame: i64) -> Result<(u32, u64)> {
        let delta = self.delta(frame)?;
        let project = FrameRate::new(self.mapping.rate[0], self.mapping.rate[1])?;
        let time = match &self.ramp {
            Some(ramp) => ramp.time(delta)?,
            None => self.mapping.time(delta)?,
        };
        let ordinal = if self.mapping.pictures {
            u64::from(self.mapping.first) + u64::from(delta)
        } else {
            match &self.timeline {
                Timeline::Movie(index) => index.ordinal(time.as_nanos()),
                Timeline::Sequence { rate, exr: false } => rate.frame_at(time),
                Timeline::Sequence { exr: true, .. } if self.ramp.is_some() => {
                    project.frame_at(time)
                }
                Timeline::Sequence { exr: true, .. } => {
                    let (n, d) = self.mapping.speed;
                    let exact = i128::from(self.mapping.first) * i128::from(d)
                        + i128::from(delta) * i128::from(n);
                    u64::try_from(exact.div_euclid(i128::from(d)))?
                }
                _ => bail!("source has no pictures"),
            }
        };
        ensure!(
            ordinal < u64::from(self.count.context("missing picture count")?),
            "picture outside source"
        );
        let pts = match &self.timeline {
            Timeline::Movie(index) => index.starts[ordinal as usize],
            Timeline::Sequence { rate, .. } => rate.time(ordinal).as_nanos().try_into()?,
            _ => bail!("source has no pictures"),
        };
        Ok((ordinal.try_into()?, pts))
    }

    pub fn pin(&self, frame: i64, uv: [f64; 2]) -> Result<Option<PinSample>> {
        self.pin
            .as_ref()
            .map(|pin| pin.sample(self.delta(frame)?, uv))
            .transpose()
    }
}

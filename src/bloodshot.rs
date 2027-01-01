//! Translate supported Bloodshot v1 edits before constructing the renderer.
mod cli;
mod media;
use anyhow::{Context, Result, bail, ensure};
pub(super) use cli::Command;
use ironshot::animation::FrameRate;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) struct Prepared {
    pub film: Value,
    pub size: Option<[u32; 2]>,
    pub shutter: Option<(u8, u16)>,
    pub markers: BTreeMap<String, u32>,
}
pub(super) fn prepare(path: &Path, overrides: &[String]) -> Result<Prepared> {
    let mut film = super::batch::project(path, overrides)?;
    let imported = ["version", "clips", "media"]
        .iter()
        .any(|&key| film.get(key).is_some());
    let object = film.as_object_mut().context("expected a project object")?;
    let shutter = match (
        object.remove("shutter_deg"),
        object.remove("shutter_samples"),
    ) {
        (None, None) => None,
        (Some(d), Some(s)) => {
            let s = serde_json::from_value::<u8>(s)?;
            let d = serde_json::from_value::<u16>(d)?;
            ensure!((1..=16).contains(&s) && d <= 360, "invalid shutter");
            Some((s, d))
        }
        _ => bail!("set both shutter_samples and shutter_deg"),
    };
    let size = object
        .remove("size")
        .map(serde_json::from_value::<[u32; 2]>)
        .transpose()?;
    if let Some([w, h]) = size {
        ensure!(
            [w, h].into_iter().all(|x| (1..=8192).contains(&x)) && w * h <= 33_554_432,
            "invalid project size"
        );
    }
    if imported {
        let doc: Document =
            serde_json::from_value(film).context("unsupported or invalid Bloodshot v1 project")?;
        film = doc.compile(path, size.context("missing size")?)?;
    }
    let markers = film
        .as_object_mut()
        .unwrap()
        .remove("markers")
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    Ok(Prepared {
        film,
        shutter,
        size,
        markers,
    })
}
fn identifier(name: &str) -> Result<()> {
    ensure!(
        (1..=128).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
        "invalid identifier {name:?}"
    );
    Ok(())
}
fn fraction(v: &Value) -> Result<(i64, u32)> {
    if let Some(n) = v.as_i64() {
        return Ok((n, 1));
    }
    let text = v.as_str().context("expected integer or fraction string")?;
    let (num, den) = text.split_once('/').unwrap_or((text, "1"));
    let den = den.parse()?;
    ensure!(den > 0, "fraction denominator must be positive");
    Ok((num.parse()?, den))
}
fn rate(v: &Value) -> Result<FrameRate> {
    let (n, d) = fraction(v)?;
    Ok(FrameRate::new(n.try_into()?, d)?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u8,
    rate: Value,
    media: BTreeMap<String, Value>,
    clips: Vec<Clip>,
    #[serde(default)]
    markers: BTreeMap<String, Value>,
    #[serde(default)]
    groups: Vec<Value>,
    #[serde(default)]
    events: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Clip {
    id: String,
    src: String,
    track: u16,
    at: u32,
    duration: u32,
    #[serde(rename = "in")]
    first: u32,
    speed: Option<Value>,
    clock: Option<String>,
    audio: Option<bool>,
    video: Option<bool>,
    #[serde(default)]
    fade_in: u32,
    #[serde(default)]
    fade_out: u32,
    #[serde(default)]
    gain_db: f32,
    opacity: Option<f32>,
    rect: Option<[i32; 4]>,
    fit: Option<String>,
    blend: Option<String>,
    #[serde(default)]
    effects: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Anchor {
    clip: String,
    edge: Option<String>,
    #[serde(default)]
    offset: i32,
}
impl Document {
    fn compile(mut self, path: &Path, size: [u32; 2]) -> Result<Value> {
        ensure!(self.version == 1, "expected Bloodshot version 1");
        ensure!(
            size.iter().all(|x| (16..=7680).contains(x) && x % 2 == 0),
            "expected even dimensions in 16..7680"
        );
        ensure!(!self.clips.is_empty(), "project has no clips");
        ensure!(
            self.groups.is_empty() && self.events.is_empty(),
            "groups and events are unsupported"
        );
        let fps = rate(&self.rate)?;
        let base = path.parent().unwrap_or(Path::new("."));
        let mut sources = BTreeMap::new();
        for (name, spec) in self.media {
            identifier(&name)?;
            let asset = media::Asset::read(spec, base).with_context(|| format!("media.{name}"))?;
            sources.insert(name, asset);
        }
        self.clips.sort_by_key(|c| (c.track, c.at));
        let mut ids = BTreeSet::new();
        let mut picture: BTreeMap<u16, Vec<Value>> = BTreeMap::new();
        let mut sound: BTreeMap<u16, Vec<Value>> = BTreeMap::new();
        let mut last = None;
        let mut length = 0;
        for c in &self.clips {
            identifier(&c.id)?;
            ensure!(ids.insert(&c.id), "duplicate clip {}", c.id);
            let end = c.at.checked_add(c.duration).context("clip end overflow")?;
            ensure!(
                c.duration > 0
                    && end <= 1_000_000
                    && c.fade_in <= c.duration
                    && c.fade_out <= c.duration - c.fade_in,
                "invalid clip duration or fades for {}",
                c.id
            );
            ensure!(
                last.is_none_or(|(tr, t)| tr != c.track || c.at >= t),
                "overlap at {} on track {}",
                c.id,
                c.track
            );
            last = Some((c.track, end));
            length = length.max(end);
            let src = sources
                .get(&c.src)
                .with_context(|| format!("unknown media {}", c.src))?;
            let (image, audio) = c
                .layers(src, fps, size, end)
                .with_context(|| format!("clip {}", c.id))?;
            if let Some(layer) = image {
                picture.entry(c.track).or_default().push(layer);
            }
            if let Some(strip) = audio {
                sound.entry(c.track).or_default().push(strip);
            }
        }
        let mut markers = BTreeMap::new();
        for (name, v) in self.markers {
            identifier(&name)?;
            let frame = if v.is_object() {
                let anchor: Anchor = serde_json::from_value(v)?;
                let c = self
                    .clips
                    .iter()
                    .find(|c| c.id == anchor.clip)
                    .context("marker references an unknown clip")?;
                let edge = match anchor.edge.as_deref().unwrap_or("start") {
                    "start" => c.at,
                    "end" => c.at + c.duration,
                    _ => bail!("invalid marker edge"),
                };
                edge.checked_add_signed(anchor.offset)
                    .context("invalid marker offset")?
            } else {
                serde_json::from_value(v)?
            };
            markers.insert(name, frame);
        }
        let mut tracks: Vec<_> = picture.into_values().collect();
        // Native film duration ends with its last picture. Extend audio tails
        // without allocating an extra full-frame plate for normal edits.
        let picture_end = tracks
            .iter()
            .filter_map(|row| row.last())
            .filter_map(|v| v["end"].as_u64())
            .max()
            .unwrap_or_default();
        if picture_end < u64::from(length) {
            tracks.push(vec![
                json!({"solid":[0,0,0,0],"start":picture_end,"end":length,"fit":"stretch"}),
            ]);
        }
        Ok(
            json!({"rate":[fps.numerator(),fps.denominator()],"tracks":tracks,"sound":sound.into_values().collect::<Vec<_>>(),"tone_map":"clip","markers":markers}),
        )
    }
}
impl Clip {
    fn layers(
        &self,
        asset: &media::Asset,
        fps: FrameRate,
        [width, height]: [u32; 2],
        end: u32,
    ) -> Result<(Option<Value>, Option<Value>)> {
        let (n, d) = self
            .speed
            .as_ref()
            .map(fraction)
            .transpose()?
            .unwrap_or((1, 1));
        let speed = n as f64 / f64::from(d);
        let audio = self.audio.unwrap_or(true) && asset.audio.is_some();
        let video = self.video.unwrap_or(true) && asset.visual.is_some();
        ensure!(audio || video, "clip has no enabled streams");
        ensure!(
            speed > 0. || (video && asset.animated && self.audio == Some(false)),
            "reverse and freeze require moving pictures and audio:false"
        );
        ensure!(speed.abs() <= 64., "speed outside supported range");
        ensure!(
            self.effects.is_empty() && self.blend.as_deref().unwrap_or("normal") == "normal",
            "effects and non-normal blending are unsupported"
        );
        ensure!(
            self.opacity.is_none_or(|x| (0.0..=1.).contains(&x))
                && (-120.0..=36.).contains(&self.gain_db),
            "invalid opacity or gain"
        );
        let clock = match self.clock.as_deref().unwrap_or("time") {
            "time" => fps,
            "pictures" => {
                ensure!(speed == 1., "picture clock requires speed 1");
                asset
                    .sequence
                    .context("picture clock requires a sequence")?
                    .0
            }
            _ => bail!("unknown clock"),
        };
        let source = |i: u32| (f64::from(self.first) + f64::from(i) * speed) / clock.as_f64();
        let last = source(self.duration - 1);
        ensure!(last >= 0., "reverse exceeds source start");
        if let Some((seq, count)) = asset.sequence {
            ensure!(
                source(0).max(last) * seq.as_f64() + 1e-9 < count as f64,
                "clip exceeds sequence"
            );
        }
        let common =
            json!({"start":self.at,"end":end,"fade_in":self.fade_in,"fade_out":self.fade_out});
        let mut image = None;
        if video {
            let mut picture = common.clone();
            picture
                .as_object_mut()
                .unwrap()
                .extend(asset.visual.as_ref().unwrap().as_object().unwrap().clone());
            picture["opacity"] = json!(self.opacity.unwrap_or(1.));
            let fit = self.fit.as_deref().unwrap_or("contain");
            ensure!(
                matches!(fit, "contain" | "cover" | "stretch"),
                "invalid fit"
            );
            picture["fit"] = json!(if picture.get("solid").is_some() {
                "stretch"
            } else {
                fit
            });
            if let Some([x, y, w, h]) = self.rect {
                ensure!(
                    w > 0
                        && h > 0
                        && [x, y, w, h]
                            .iter()
                            .all(|v| v.unsigned_abs() <= 15360 && v % 2 == 0),
                    "invalid rect"
                );
                picture["plate_rect"] = json!([
                    x as f32 / width as f32,
                    y as f32 / height as f32,
                    w as f32 / width as f32,
                    h as f32 / height as f32
                ]);
            }
            if asset.animated {
                let mut keys = vec![(0, source(0))];
                // Stop on the last displayed picture if the exclusive endpoint
                // would cross the beginning of the source.
                if source(self.duration) < 0. && self.duration > 1 {
                    keys.push((self.duration - 1, last));
                }
                keys.push((self.duration, source(self.duration).max(0.)));
                picture["plate_keys"] = json!(keys);
            }
            image = Some(picture);
        }
        let strip = audio.then(|| {
            let mut s = common;
            s["input"] = json!(asset.audio);
            s["gain_db"] = json!(self.gain_db);
            s["keys"] = json!([[0, source(0)], [self.duration, source(self.duration)]]);
            s
        });
        Ok((image, strip))
    }
}

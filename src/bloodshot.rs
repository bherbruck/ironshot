//! Translate supported Bloodshot v1 edits before constructing the renderer.
mod cli;
mod media;
mod pin;
mod span;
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
    prepare_inner(path, overrides, false)
}
fn prepare_inner(path: &Path, overrides: &[String], child: bool) -> Result<Prepared> {
    prepare_value(super::batch::project(path, overrides)?, path, child)
}
pub(super) fn prepare_value(mut film: Value, path: &Path, child: bool) -> Result<Prepared> {
    let imported = ["version", "clips", "media"]
        .iter()
        .any(|&key| film.get(key).is_some());
    ensure!(
        !child || imported,
        "linked composition must be a Bloodshot v1 project"
    );
    ensure!(film.get("bin").is_none(), "unexpected bin field");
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
        ensure!(
            film.get("events").is_none_or(Value::is_object),
            "events: expected a map of media IDs to event arrays"
        );
        let doc: Document =
            serde_json::from_value(film).context("unsupported or invalid Bloodshot v1 project")?;
        film = doc.compile(path, size.context("missing size")?, child)?;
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
pub(crate) fn identifier(name: &str) -> Result<()> {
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
    groups: BTreeMap<String, Value>,
    #[serde(default)]
    events: BTreeMap<String, Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Clip {
    matte: Option<crate::project::masks::Mask>,
    pin: Option<Value>,
    #[serde(default)]
    matte_visible: bool,
    parent: Option<String>,
    id: String,
    src: String,
    track: u16,
    at: u32,
    duration: u32,
    #[serde(rename = "in")]
    first: u32,
    speed: Option<Value>,
    ramp: Option<Value>,
    clock: Option<String>,
    audio: Option<bool>,
    video: Option<bool>,
    #[serde(default)]
    fade_in: u32,
    #[serde(default)]
    fade_out: u32,
    #[serde(default = "crate::sound::unity")]
    gain_db: crate::plate::transform::Curve,
    #[serde(default, deserialize_with = "crate::sound::sample_offset")]
    audio_offset_samples: Option<i32>,
    opacity: Option<f32>,
    rect: Option<[i32; 4]>,
    fit: Option<String>,
    blend: Option<String>,
    transform: Option<Value>,
    curve_handles: Option<[u32; 2]>,
    fit_align: Option<Value>,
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
    fn compile(mut self, path: &Path, size: [u32; 2], child: bool) -> Result<Value> {
        ensure!(self.version == 1, "expected Bloodshot version 1");
        ensure!(
            size.iter().all(|x| (16..=7680).contains(x) && x % 2 == 0),
            "expected even dimensions in 16..7680"
        );
        ensure!(!child || !self.clips.is_empty(), "empty child composition");
        media::merge_events(&mut self.media, &mut self.events)?;
        for name in self.groups.keys() {
            identifier(name)?;
        }
        let fps = rate(&self.rate)?;
        let base = path.parent().unwrap_or(Path::new("."));
        let mut sources = BTreeMap::new();
        let mut luts = BTreeMap::new();
        let mut compositions = BTreeMap::new();
        let mut pixels = 0u64;
        let by_picture: BTreeSet<_> = self
            .clips
            .iter()
            .filter(|c| c.clock.as_deref() == Some("pictures") || c.ramp.is_some())
            .map(|c| c.src.as_str())
            .collect();
        let mut embeds = Vec::new();
        let mut embedded = 0;
        for (name, spec) in &self.media {
            if spec["type"] == "text"
                && let Some(guide_id) = spec.get("text_path")
            {
                let id = guide_id.as_str().context("expected text_path ID")?;
                let guide = self
                    .media
                    .get(id)
                    .filter(|v| v["type"] == "path")
                    .context("text_path must name a path")?;
                embedded += serde_json::to_vec(guide)?.len();
                ensure!(embedded <= 16 * 1024 * 1024, "too many text path copies");
                embeds.push((name.clone(), guide.clone()));
            }
        }
        for (name, path) in embeds {
            self.media.get_mut(&name).unwrap()["text_path"] = path;
        }
        for (name, spec) in self.media {
            identifier(&name)?;
            if let Some(path) = spec
                .as_str()
                .filter(|p| p.to_ascii_lowercase().ends_with(".cube"))
            {
                luts.insert(name, path.to_owned());
                continue;
            }
            let mut asset = if spec["type"] == "comp" {
                ensure!(!child, "only one level of child compositions is supported");
                let (film, source, area) = media::composition(&name, spec, base)
                    .with_context(|| format!("media.{name}"))?;
                pixels += area;
                ensure!(
                    compositions.len() < 4 && pixels <= 3840 * 2160,
                    "composition canvas budget exceeded"
                );
                compositions.insert(name.clone(), film);
                source
            } else {
                media::Asset::read(spec, base).with_context(|| format!("media.{name}"))?
            };
            if by_picture.contains(name.as_str()) && asset.animated && asset.sequence.is_none() {
                let file = asset
                    .visual
                    .as_ref()
                    .and_then(|v| v["plate"].as_str())
                    .context("missing movie")?;
                asset.pictures =
                    Some(crate::plate::timing::PictureTimes::probe(&base.join(file))?.starts);
            }
            sources.insert(name, asset);
        }
        let events = media::compile_events(self.events, &sources)?;
        self.clips.sort_by_key(|c| (c.track, c.at));
        let mut pins = pin::Compiler::new(base, fps, size, &self.clips, &sources);
        let mut ids = BTreeSet::new();
        let mut picture: BTreeMap<u16, Vec<Value>> = BTreeMap::new();
        let mut sound: BTreeMap<u16, Vec<Value>> = BTreeMap::new();
        let producers: BTreeSet<_> = self
            .clips
            .iter()
            .filter_map(|c| c.matte.as_ref().map(|m| m.clip.as_str()))
            .collect();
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
            if let Some(mut layer) = image {
                if let Some(spec) = &c.pin {
                    layer["pin"] = pins
                        .compile(c, spec)
                        .with_context(|| format!("clip {}.pin", c.id))?;
                }
                if events.contains_key(&c.src) {
                    layer["event_source"] = json!({"media":c.src,"clip":c.id});
                }
                if producers.contains(c.id.as_str()) {
                    layer["matte_source"] = json!(c.id);
                    layer["matte_visible"] = json!(c.matte_visible);
                }
                if let Some(mask) = &c.matte {
                    layer["track_matte"] = json!(mask);
                }
                picture.entry(c.track).or_default().push(layer);
            } else {
                ensure!(c.pin.is_none(), "pin requires a picture");
                ensure!(
                    c.matte.is_none() && c.parent.is_none(),
                    "matte and parent require a picture"
                );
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
        let mut film = json!({"rate":[fps.numerator(),fps.denominator()],"sound":sound.into_values().collect::<Vec<_>>(),"tone_map":"clip","markers":markers,"frame_locked":true});
        // Move embedded motion tracks instead of copying them through json!().
        film["tracks"] = Value::Array(tracks.into_iter().map(Value::Array).collect());
        if !events.is_empty() {
            film["events"] = Value::Object(events);
        }
        if !self.groups.is_empty() {
            film["groups"] = json!(self.groups);
            film["group_canvas"] = json!(size);
        }
        if !luts.is_empty() {
            film["luts"] = json!(luts);
        }
        if self.clips.is_empty() {
            film["bin"] = json!(sources.keys().chain(luts.keys()).collect::<BTreeSet<_>>());
        }
        if !compositions.is_empty() {
            film["compositions"] = Value::Object(compositions.into_iter().collect());
        }
        Ok(film)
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
        ensure!(
            self.curve_handles
                .is_none_or(|handles| handles.iter().all(|&v| v <= 1_000_000)),
            "invalid curve handles"
        );
        let audio = self.audio.unwrap_or(true) && asset.audio.is_some();
        let video = self.video.unwrap_or(true) && asset.visual.is_some();
        ensure!(audio || video, "clip has no enabled streams");
        ensure!(
            speed > 0. || (video && asset.animated && self.audio == Some(false)),
            "reverse and freeze require moving pictures and audio:false"
        );
        ensure!(speed.abs() <= 64., "speed outside supported range");
        ensure!(
            video
                || (self.effects.is_empty()
                    && self.transform.is_none()
                    && self.fit_align.is_none()
                    && self.blend.is_none()),
            "picture controls require video"
        );
        ensure!(
            self.opacity.is_none_or(|x| (0.0..=1.).contains(&x)),
            "invalid opacity"
        );
        self.gain_db.validate(-120.0..=36.).context("gain_db")?;
        if self.audio_offset_samples.is_some() {
            ensure!(
                speed == 1. && asset.audio.is_some(),
                "audio_offset_samples requires an audio stream at speed 1"
            );
        }
        let clock = match self.clock.as_deref().unwrap_or("time") {
            "time" => fps,
            "pictures" => {
                ensure!(
                    speed == 1.
                        && !asset
                            .visual
                            .as_ref()
                            .is_some_and(|v| v.get("composition").is_some()),
                    "picture clock requires a movie or sequence at speed 1"
                );
                if let Some(times) = &asset.pictures {
                    ensure!(
                        u64::from(self.first) + u64::from(self.duration) <= times.len() as u64,
                        "clip exceeds movie pictures"
                    );
                    fps
                } else {
                    asset
                        .sequence
                        .context("picture clock requires a movie or sequence")?
                        .0
                }
            }
            _ => bail!("unknown clock"),
        };
        let source = |i: u32| (f64::from(self.first) + f64::from(i) * speed) / clock.as_f64();
        let mapping = crate::plate::Clock {
            pictures: self.clock.as_deref() == Some("pictures") && asset.pictures.is_some(),
            first: self.first,
            speed: (n, d),
            rate: [clock.numerator(), clock.denominator()],
        };
        let mut remap = None;
        if let Some(spec) = &self.ramp {
            ensure!(
                self.speed.is_none()
                    && self.audio_offset_samples.is_none()
                    && self.clock.as_deref().unwrap_or("time") == "time"
                    && video
                    && asset.animated,
                "ramp requires moving video, time clock and no speed or audio offset"
            );
            ensure!(
                matches!(
                    (self.audio, spec.get("sound").and_then(Value::as_str)),
                    (Some(false), None)
                ) || (self.audio == Some(true) && audio && spec["sound"] == "varispeed"),
                "set audio:false or use audio:true with ramp.sound varispeed"
            );
            let frames = if let Some((rate, count)) = asset.sequence {
                ensure!(
                    asset
                        .visual
                        .as_ref()
                        .is_some_and(|v| v.get("plate_files").is_some())
                        && rate == fps,
                    "ramps require a sequence at the project rate"
                );
                count
            } else {
                let times = asset
                    .pictures
                    .as_ref()
                    .context("ramps require movie pictures")?;
                ensure!(
                    times.iter().enumerate().all(|(i, t)| u128::from(*t)
                        .abs_diff(fps.time(i as u64).as_nanos())
                        < 510_000),
                    "ramp requires constant-rate movie pictures at project rate"
                );
                times.len()
            };
            let ramp = crate::plate::ramp::Ramp::new(spec.clone(), fps, self.first, self.duration)?;
            ramp.check_source(frames as u64)?;
            if audio {
                remap = Some(
                    (0..=self.duration)
                        .map(|i| Ok((i, ramp.continuous_seconds(i)?)))
                        .collect::<Result<Vec<_>>>()?,
                );
            }
        }
        let last = mapping.time(self.duration - 1)?;
        if self.ramp.is_none()
            && !mapping.pictures
            && let Some(span) = asset.span
        {
            span.check(fps, self, n, d, video)?;
        }
        if self.ramp.is_none()
            && let Some((seq, count)) = asset.sequence
        {
            ensure!(
                seq.frame_at(mapping.time(0)?.max(last)) < count as u64,
                "clip exceeds sequence or composition"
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
            if let Some(parent) = &self.parent {
                picture["parent"] = json!(parent);
            }
            picture["opacity"] = json!(self.opacity.unwrap_or(1.));
            if let Some(mode) = &self.blend {
                picture["blend"] = json!(mode.parse::<ironshot::edit::BlendMode>()?.to_string());
            }
            if let Some(transform) = &self.transform {
                picture["transform"] = transform.clone();
            }
            if let Some(align) = &self.fit_align {
                picture["fit_align"] = align.clone();
            }
            if !self.effects.is_empty() {
                picture["effects"] = json!(self.effects);
            }
            picture["plate_canvas"] = json!([width, height]);
            let fit = self.fit.as_deref().unwrap_or("contain");
            ensure!(
                matches!(fit, "contain" | "cover" | "stretch"),
                "invalid fit"
            );
            picture["fit"] = json!(if picture.get("solid").is_some()
                || picture.get("generator").is_some()
            {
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
                picture["plate_clock"] = json!(mapping);
                if let Some(ramp) = &self.ramp {
                    picture["plate_ramp"] = ramp.clone();
                }
            }
            image = Some(picture);
        }
        let strip = audio.then(|| {
            let mut s = common;
            s["input"] = json!(asset.audio);
            s["gain_db"] = json!(self.gain_db);
            s["equal_power_fades"] = json!(true);
            if let Some(offset) = self.audio_offset_samples {
                s["audio_offset_samples"] = json!(offset);
            }
            s["keys"] = if let Some(points) = remap {
                json!(points)
            } else {
                // A picture clock only addresses video ordinals. Sound runs
                // in real time from 'in' on the project clock, even for VFR.
                json!([[0, source(0)], [self.duration, source(self.duration)]])
            };
            s
        });
        Ok((image, strip))
    }
}

#[cfg(test)]
mod event_tests {
    use super::*;

    fn project() -> Value {
        json!({
            "version":1,"size":[16,16],"rate":24,
            "media":{"dial":{
                "type":"image_sequence","rate":24,"files":["openpbr.png"],
                "frame_origin":-7,
                "events":[{"id":"tick","kind":"contact","picture":0,"meta":{"ok":true}}]
            }},
            "clips":[
                {"id":"a","src":"dial","track":0,"at":0,"in":0,"duration":1},
                {"id":"b","src":"dial","track":0,"at":1,"in":0,"duration":1}
            ]
        })
    }

    fn compile(doc: Value) -> Result<Value> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/bloodshot/project.json");
        Ok(prepare_value(doc, &path, false)?.film)
    }

    #[test]
    fn inline_and_mapped_events_share_one_source_across_clips() -> Result<()> {
        let mut doc = project();
        let film = compile(doc.clone())?;
        let items = doc["media"]["dial"]
            .as_object_mut()
            .unwrap()
            .remove("events")
            .unwrap();
        doc["events"] = json!({"dial":items});
        assert_eq!(compile(doc)?, film);
        assert_eq!(
            film["events"],
            json!({"dial":{"frame_origin":-7,"events":items}})
        );
        for (i, id) in ["a", "b"].into_iter().enumerate() {
            let layer = &film["tracks"][0][i];
            assert_eq!(layer["event_source"], json!({"media":"dial","clip":id}));
            assert!(layer.get("events").is_none());
        }
        Ok(())
    }

    #[test]
    fn event_bindings_are_checked_even_for_unused_media() {
        for bad in [
            json!(null),
            json!([]),
            json!({"unknown":[]}),
            json!({"dial":[]}),
        ] {
            let mut doc = project();
            doc["events"] = bad;
            assert!(compile(doc).is_err());
        }
        for bad in [json!(1), json!(0.0), json!("0"), json!(false)] {
            let mut doc = project();
            doc["clips"] = json!([]);
            doc["media"]["dial"]["events"][0]["picture"] = bad;
            assert!(compile(doc).is_err());
        }
        let mut doc = project();
        doc["media"]["dial"] = json!({"type":"solid","events":[]});
        assert!(compile(doc).is_err());
    }

    #[test]
    fn linked_composition_events_have_independent_namespaces_and_bounds() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("root.json");
        let mut doc = json!({
            "version":1,"size":[16,16],"rate":24,
            "media":{"part":{"type":"solid"}},
            "events":{"part":[{"id":"contact","kind":"hit","picture":0}]},
            "clips":[{"id":"inner","src":"part","track":0,"at":0,"in":0,"duration":2}]
        });
        std::fs::write(dir.path().join("child.json"), serde_json::to_vec(&doc)?)?;
        doc["media"]["part"] = json!({"type":"comp","path":"child.json"});
        doc["events"]["part"][0]["picture"] = json!(1);
        doc["clips"][0]["id"] = json!("outer");
        let film = prepare_value(doc.clone(), &path, false)?.film;
        let child = &film["compositions"]["part"];
        assert_eq!(film["events"]["part"]["events"][0]["picture"], 1);
        assert_eq!(child["events"]["part"]["events"][0]["picture"], 0);
        assert_eq!(child["tracks"][0][0]["event_source"]["clip"], "inner");
        doc["events"]["part"][0]["picture"] = json!(2);
        assert!(prepare_value(doc, &path, false).is_err());
        Ok(())
    }
}

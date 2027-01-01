//! Edit the authored v1 document. Compiling it to native tracks is a
//! validation step only, so saves retain clip IDs, source clocks and links.
use super::{parent, relative_base};
use crate::bloodshot::{Clip, Document, fraction, identifier};
use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, clap::Args)]
pub(crate) struct Apply {
    /// Authored Bloodshot v1 JSON file.
    file: PathBuf,
    /// JSON operations, a file containing them or an undo receipt, or - for stdin.
    #[arg(long)]
    ops: String,
    /// Require this exact input revision.
    #[arg(long)]
    base: Option<String>,
    /// New project filename. Existing files are never replaced.
    #[arg(
        short,
        long = "out",
        visible_alias = "output",
        required_unless_present = "dry_run"
    )]
    output: Option<PathBuf>,
    /// Check the batch without writing.
    #[arg(long)]
    dry_run: bool,
    /// Emit a guarded inverse operation list in the JSON reply.
    #[arg(long)]
    with_undo: bool,
    /// Omit the full project from the reply.
    #[arg(long)]
    compact: bool,
}

// Bloodshot revisions hash sorted, compact, ASCII JSON. In particular,
// non-BMP text uses surrogate pairs and small exponents have two digits.
struct Canonical;

pub(super) fn commit(file: PathBuf, ops: Vec<Value>, output: PathBuf) -> Result<()> {
    Apply {
        file,
        ops: serde_json::to_string(&ops)?,
        output: Some(output),
        with_undo: false,
        dry_run: false,
        compact: true,
        base: None,
    }
    .run()
}
impl serde_json::ser::Formatter for Canonical {
    fn write_string_fragment<W: ?Sized + Write>(
        &mut self,
        out: &mut W,
        text: &str,
    ) -> io::Result<()> {
        for unit in text.encode_utf16() {
            if unit < 127 {
                out.write_all(&[unit as u8])?;
            } else {
                write!(out, "\\u{unit:04x}")?;
            }
        }
        Ok(())
    }

    fn write_f64<W: ?Sized + Write>(&mut self, out: &mut W, n: f64) -> io::Result<()> {
        let text = format!("{n:?}");
        if let Some((mantissa, exponent)) = text.split_once('e') {
            write!(out, "{mantissa}e{:+03}", exponent.parse::<i32>().unwrap())
        } else {
            out.write_all(text.as_bytes())
        }
    }
}

pub(super) fn revision(doc: &Value) -> String {
    let mut sorted = doc.clone();
    sorted.sort_all_objects();
    let mut bytes = Vec::new();
    sorted
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut bytes, Canonical,
        ))
        .expect("JSON values serialize into a Vec");
    format!("{:x}", Sha256::digest(&bytes))
}

const MAX_BYTES: u64 = 16 * 1024 * 1024;
fn read(reader: impl Read) -> Result<Value> {
    let mut bytes = vec![];
    reader.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "JSON exceeds 16 MiB");
    Ok(serde_json::from_slice(&bytes)?)
}

fn operations(arg: &str) -> Result<Vec<Value>> {
    let mut data = if arg == "-" {
        read(io::stdin().lock())?
    } else if arg.trim_start().starts_with(['[', '{']) {
        read(arg.as_bytes())?
    } else {
        read(fs::File::open(arg).context("opening operations file")?)?
    };
    if data.get("undo").is_some() {
        ensure!(
            data["revision"].is_string()
                && data["undo"][0] == json!({"op":"guard","revision":data["revision"]}),
            "invalid undo receipt"
        );
        data = data["undo"].take();
    }
    let Value::Array(ops) = data else {
        bail!("expected a JSON array of operations")
    };
    ensure!(ops.len() <= 100_000, "too many operations");
    Ok(ops)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Op {
    Group {
        id: String,
        group: Value,
    },
    Ungroup {
        id: String,
    },
    Add {
        clip: Value,
    },
    Duplicate {
        id: String,
        new_id: String,
        at: u32,
        track: u16,
    },
    Split {
        id: String,
        at: u32,
        new_id: String,
    },
    Set {
        id: String,
        fields: Value,
    },
    Slip {
        id: String,
        delta: i32,
        rejoin: Option<String>,
    },
    Trim {
        id: String,
        start: Option<u32>,
        end: Option<u32>,
        #[serde(default)]
        ripple: bool,
    },
    Remove {
        id: String,
        #[serde(default)]
        ripple: bool,
    },
    Roll {
        left: String,
        right: String,
        delta: i32,
    },
    Slide {
        id: String,
        delta: i32,
    },
    Insert {
        clip: Value,
        right_id: Option<String>,
    },
    Lift {
        track: u16,
        start: u32,
        end: u32,
        right_id: Option<String>,
        #[serde(default)]
        ripple: bool,
    },
    Marker {
        name: String,
        at: Option<u32>,
        clip: Option<String>,
        edge: Option<String>,
        offset: Option<i32>,
    },
    Unmarker {
        name: String,
    },
    Shutter {
        degrees: Option<u16>,
        samples: Option<u8>,
    },
    Media {
        id: String,
        path: Option<String>,
        source: Option<Value>,
        #[serde(rename = "type")]
        kind: Option<String>,
    },
    Generate {
        id: String,
        source: Value,
    },
    Unmedia {
        id: String,
    },
    Guard {
        revision: String,
    },
    Delta {
        clip_order: Option<BTreeMap<String, usize>>,
        clip_keys: Option<BTreeMap<String, Value>>,
        marker_keys: Option<BTreeMap<String, Value>>,
        marker_map: Option<bool>,
        group_map: Option<bool>,
    },
}

// Keep absent optional members absent. In particular {} and a missing
// marker map have different revision IDs.
#[derive(Clone, Deserialize, Serialize)]
struct Project {
    #[serde(skip)]
    copied_bytes: u64,
    clips: Vec<Value>,
    media: BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    markers: Option<BTreeMap<String, Value>>,
    #[serde(flatten)]
    settings: BTreeMap<String, Value>,
}

fn check_clip(c: &Value) -> Result<()> {
    ensure!(c.is_object(), "expected a clip object");
    let clip: Clip = serde_json::from_value(c.clone()).context("invalid clip")?;
    identifier(&clip.id)?;
    identifier(&clip.src)?;
    ensure!(clip.duration > 0, "duration must be positive");
    if let Some(speed) = &clip.speed {
        fraction(speed)?;
    }
    Ok(())
}

// Required integers are u32/u16 fields checked at input and on add/set.
// Use i64 for arithmetic so even a full signed delta fits.
fn num(c: &Value, key: &str) -> i64 {
    c[key].as_i64().expect("checked integer clip field")
}
fn at(c: &Value) -> i64 {
    num(c, "at")
}
fn end(c: &Value) -> i64 {
    at(c) + num(c, "duration")
}
fn id(c: &Value) -> &str {
    c["id"].as_str().expect("checked clip ID")
}

fn source_shift(c: &mut Value, advance: i128) -> Result<()> {
    let first = i128::from(num(c, "in")) + advance;
    c["in"] = json!(u32::try_from(first).context("source 'in' is negative or too large")?);
    Ok(())
}

fn retime(c: &mut Value, head: i64, tail: i64) -> Result<()> {
    if head == 0 && tail == 0 {
        return Ok(());
    }
    let (n, d) = c.get("speed").map(fraction).transpose()?.unwrap_or((1, 1));
    let ticks = i128::from(head) * i128::from(n);
    ensure!(
        ticks % i128::from(d) == 0,
        "clip {}: fractional 'in' at this speed",
        id(c)
    );
    if let Some(ramp) = c.get_mut("ramp") {
        let offset = ramp["offset"]
            .as_i64()
            .unwrap_or_default()
            .checked_add(head)
            .context("ramp offset overflow")?;
        ramp["offset"] = json!(u32::try_from(offset).context("trim before ramp start")?);
    } else {
        source_shift(c, ticks / i128::from(d))?;
    }

    // Keep keys outside the visible interval, including the easing on the
    // outgoing segment. Inserting interpolated endpoint keys changes curves.
    let mut multi = false;
    let shift = |curve: &mut Value| -> Result<bool> {
        if let Some(keys) = curve
            .as_array_mut()
            .filter(|v| v.first().is_some_and(Value::is_object))
        {
            for key in keys.iter_mut() {
                let t = key["at"]
                    .as_i64()
                    .context("animation key needs integer at")?;
                key["at"] = json!(t.checked_sub(head).context("key time overflow")?);
            }
            return Ok(keys.len() > 1);
        }
        Ok(false)
    };
    if let Some(gain) = c.get_mut("gain_db") {
        multi |= shift(gain)?;
    }
    if let Some(transform) = c.get_mut("transform") {
        for curve in transform
            .as_object_mut()
            .context("invalid transform")?
            .values_mut()
        {
            multi |= shift(curve)?;
        }
    }
    if let Some(effects) = c.get_mut("effects") {
        for effect in effects.as_array_mut().context("invalid effects")? {
            for curve in effect
                .as_object_mut()
                .context("invalid effect")?
                .values_mut()
            {
                multi |= shift(curve)?;
            }
        }
    }
    if let Some(align) = c.get_mut("fit_align") {
        for axis in align.as_array_mut().context("invalid fit_align")? {
            shift(axis)?;
        }
    }
    if multi || c.get("curve_handles").is_some() {
        let [a, b] = c
            .get("curve_handles")
            .map(|v| serde_json::from_value::<[u32; 2]>(v.clone()))
            .transpose()?
            .unwrap_or_default();
        let handles = [(i64::from(a) + head).max(0), (i64::from(b) + tail).max(0)];
        if handles == [0, 0] {
            c.as_object_mut().unwrap().remove("curve_handles");
        } else {
            c["curve_handles"] = json!(handles);
        }
    }
    let duration = num(c, "duration") - head - tail;
    ensure!(duration > 0, "edit must leave at least one frame");
    c["duration"] = json!(u32::try_from(duration)?);
    Ok(())
}

fn reposition(clip: &mut Value, delta: i64) -> Result<()> {
    clip["at"] = json!(u32::try_from(at(clip) + delta).context("edit exceeds timeline")?);
    Ok(())
}

impl Project {
    fn parse(raw: &Value) -> Result<Self> {
        ensure!(
            raw["version"] == 1 && raw.get("markers").is_none_or(Value::is_object),
            "apply requires a Bloodshot v1 project"
        );
        let doc: Self = serde_json::from_value(raw.clone())?;
        ensure!(
            doc.settings.contains_key("shutter_samples")
                == doc.settings.contains_key("shutter_deg"),
            "set both shutter_samples and shutter_deg"
        );
        let mut seen = BTreeSet::new();
        for c in &doc.clips {
            check_clip(c)?;
            ensure!(seen.insert(id(c)), "duplicate clip {}", id(c));
        }
        Ok(doc)
    }

    fn find(&self, name: &str) -> Result<usize> {
        self.clips
            .iter()
            .position(|c| id(c) == name)
            .with_context(|| format!("unknown clip {name:?}"))
    }

    fn fresh(&self, name: &str) -> Result<()> {
        identifier(name)?;
        ensure!(
            !self.clips.iter().any(|c| id(c) == name),
            "duplicate clip {name:?}"
        );
        Ok(())
    }

    fn duplicate(&mut self, index: usize) -> Result<Value> {
        // Charge copies of dense curves before allocating second copies.
        self.copied_bytes += serde_json::to_vec(&self.clips[index])?.len() as u64;
        ensure!(
            self.copied_bytes <= 2 * MAX_BYTES,
            "batch exceeds clip duplication budget"
        );
        Ok(self.clips[index].clone())
    }

    fn split(&mut self, index: usize, cut: i64, name: &str) -> Result<()> {
        ensure!(
            !self
                .clips
                .iter()
                .any(|c| c["matte"]["clip"] == self.clips[index]["id"]),
            "unlink matte consumers before splitting the source"
        );
        self.fresh(name)?;
        let mut right = self.duplicate(index)?;
        let left = &mut self.clips[index];
        let head = cut - at(left);
        let tail = end(left) - cut;
        ensure!(
            head > 0 && tail > 0,
            "split must be strictly inside the clip"
        );
        ensure!(
            head >= left["fade_in"].as_i64().unwrap_or(0)
                && tail >= left["fade_out"].as_i64().unwrap_or(0),
            "cannot split inside a fade"
        );
        left.as_object_mut().unwrap().remove("fade_out");
        right.as_object_mut().unwrap().remove("fade_in");
        retime(left, 0, tail)?;
        retime(&mut right, head, 0)?;
        right["at"] = json!(cut);
        right["id"] = json!(name);
        if let Some(markers) = &mut self.markers {
            for binding in markers.values_mut() {
                if binding["clip"] == id(left) && binding["edge"] == "end" {
                    binding["clip"] = json!(name);
                }
            }
        }
        self.clips.insert(index + 1, right);
        Ok(())
    }

    fn shorten(
        &mut self,
        name: &str,
        trim: Option<(Option<u32>, Option<u32>)>,
        ripple: bool,
    ) -> Result<()> {
        let index = self.find(name)?;
        let c = &mut self.clips[index];
        let track = num(c, "track");
        let old_end = end(c);
        let shift = if let Some((start, stop)) = trim {
            ensure!(
                start.is_some() || stop.is_some(),
                "trim requires start or end"
            );
            let head = start.map(i64::from).unwrap_or(at(c)) - at(c);
            let tail = old_end - stop.map(i64::from).unwrap_or(old_end);
            ensure!(head >= 0 && tail >= 0, "trim range outside clip");
            retime(c, head, tail)?;
            if !ripple {
                reposition(c, head)?;
            }
            -head - tail
        } else {
            -num(&self.clips.remove(index), "duration")
        };
        if ripple {
            for next in &mut self.clips {
                if num(next, "track") == track && at(next) >= old_end {
                    reposition(next, shift)?;
                }
            }
        }
        Ok(())
    }

    fn edges(&mut self, l: usize, r: usize, delta: i64) -> Result<()> {
        retime(&mut self.clips[l], 0, -delta)?;
        retime(&mut self.clips[r], delta, 0)?;
        reposition(&mut self.clips[r], delta)
    }

    fn splice(
        &mut self,
        track: i64,
        start: i64,
        stop: i64,
        mut insert: Option<Value>,
        right_id: Option<String>,
        ripple: bool,
    ) -> Result<()> {
        let shift = insert
            .as_ref()
            .map_or(if ripple { start - stop } else { 0 }, |c| {
                num(c, "duration")
            });
        let mut spans = self
            .clips
            .iter()
            .enumerate()
            .filter(|(_, c)| num(c, "track") == track && at(c) < start && end(c) > stop);
        if let Some((index, _)) = spans.next() {
            ensure!(spans.next().is_none(), "multiple clips span the cut");
            let right = right_id.context("split requires right_id")?;
            ensure!(
                insert.as_ref().is_none_or(|c| id(c) != right),
                "duplicate right_id"
            );
            self.split(index, stop, &right)?;
        } else {
            ensure!(right_id.is_none(), "omit right_id when no clip is split");
        }
        for mut c in std::mem::take(&mut self.clips) {
            if num(&c, "track") == track && end(&c) > start {
                let (a, b) = (at(&c), end(&c));
                if a >= stop {
                    self.clips.extend(insert.take());
                    reposition(&mut c, shift)?;
                } else if a < start {
                    retime(&mut c, 0, b - start)?;
                } else if b > stop {
                    retime(&mut c, stop - a, 0)?;
                    reposition(&mut c, stop - a + shift)?;
                } else {
                    continue;
                }
            }
            self.clips.push(c);
        }
        self.clips.extend(insert);
        Ok(())
    }

    fn apply(&mut self, ops: Vec<Value>, base: &str) -> Result<()> {
        let guarded = ops.first().is_some_and(|v| v["op"] == "guard");
        let count = ops.len();
        for (i, raw) in ops.into_iter().enumerate() {
            (|| -> Result<()> {
                let fields = raw.as_object().context("expected an operation object")?;
                ensure!(
                    fields.values().all(|v| !v.is_null()),
                    "null operation argument"
                );
                let op = serde_json::from_value(raw)?;
                match op {
                    Op::Guard { revision } => {
                        ensure!(i == 0, "guard must be first");
                        ensure!(
                            revision == base,
                            "stale revision: undo requires the exact edited project"
                        );
                    }
                    Op::Delta {
                        clip_order,
                        clip_keys,
                        marker_keys,
                        marker_map,
                        group_map,
                    } => {
                        ensure!(
                            guarded && i + 1 == count,
                            "delta requires a guard and must be last"
                        );
                        ensure!(
                            clip_order.is_some()
                                || clip_keys.is_some()
                                || marker_keys.is_some()
                                || marker_map.is_some()
                                || group_map.is_some(),
                            "empty delta"
                        );
                        if let Some(order) = clip_order {
                            ensure!(!order.is_empty(), "empty clip order");
                            let mut slots = vec![None; self.clips.len()];
                            let mut remaining = vec![];
                            let mut moves = order;
                            for clip in std::mem::take(&mut self.clips) {
                                if let Some(index) = moves.remove(id(&clip)) {
                                    let slot =
                                        slots.get_mut(index).context("invalid clip position")?;
                                    ensure!(
                                        slot.replace(clip).is_none(),
                                        "duplicate clip position"
                                    );
                                } else {
                                    remaining.push(clip);
                                }
                            }
                            ensure!(moves.is_empty(), "unknown clip in order");
                            let mut remaining = remaining.into_iter();
                            for slot in slots {
                                self.clips.push(
                                    slot.or_else(|| remaining.next())
                                        .context("invalid clip order")?,
                                );
                            }
                        }
                        for (name, fields) in clip_keys.unwrap_or_default() {
                            let i = self.find(&name)?;
                            restore_keys(&mut self.clips[i], fields, false)?;
                            check_clip(&self.clips[i])?;
                        }
                        for (name, fields) in marker_keys.unwrap_or_default() {
                            let marker = self
                                .markers
                                .as_mut()
                                .and_then(|m| m.get_mut(&name))
                                .context("unknown marker")?;
                            restore_keys(marker, fields, true)?;
                        }
                        if let Some(create) = group_map {
                            if create {
                                ensure!(
                                    self.settings.insert("groups".into(), json!({})).is_none(),
                                    "groups already present"
                                );
                            } else {
                                ensure!(
                                    self.settings
                                        .remove("groups")
                                        .is_some_and(|v| v == json!({})),
                                    "group_map requires an empty map"
                                );
                            }
                        }
                        if let Some(create) = marker_map {
                            ensure!(
                                if create {
                                    self.markers.is_none()
                                } else {
                                    self.markers.as_ref().is_some_and(BTreeMap::is_empty)
                                },
                                "marker_map can only create or drop an empty map"
                            );
                            self.markers = create.then(BTreeMap::new);
                        }
                    }
                    _ => self.edit(op)?,
                }
                Ok(())
            })()
            .with_context(|| format!("ops[{i}]"))?;
        }
        Ok(())
    }

    fn edit(&mut self, op: Op) -> Result<()> {
        match op {
            Op::Add { clip } => {
                check_clip(&clip)?;
                self.fresh(id(&clip))?;
                self.clips.push(clip);
            }
            Op::Insert { clip, right_id } => {
                check_clip(&clip)?;
                self.fresh(id(&clip))?;
                self.splice(
                    num(&clip, "track"),
                    at(&clip),
                    at(&clip),
                    Some(clip),
                    right_id,
                    true,
                )?;
            }
            Op::Lift {
                track,
                start,
                end,
                right_id,
                ripple,
            } => {
                ensure!(start < end, "lift requires start < end");
                self.splice(
                    track.into(),
                    start.into(),
                    end.into(),
                    None,
                    right_id,
                    ripple,
                )?;
            }
            Op::Duplicate {
                id,
                new_id,
                at,
                track,
            } => {
                self.fresh(&new_id)?;
                let mut copy = self.duplicate(self.find(&id)?)?;
                copy["id"] = json!(new_id);
                copy["at"] = json!(at);
                copy["track"] = json!(track);
                self.clips.push(copy);
            }
            Op::Set { id, fields } => {
                let index = self.find(&id)?;
                let Value::Object(fields) = fields else {
                    bail!("set requires a fields object")
                };
                ensure!(
                    !fields.is_empty() && !fields.contains_key("id"),
                    "set requires fields other than id"
                );
                ensure!(
                    fields
                        .iter()
                        .all(|(k, v)| !v.is_null() || matches!(k.as_str(), "matte" | "parent")),
                    "set requires explicit clip field values"
                );
                let c = &mut self.clips[index];
                for (key, value) in fields {
                    if value.is_null() {
                        c.as_object_mut().unwrap().remove(&key);
                    } else {
                        c[key] = value;
                    }
                }
                check_clip(c)?;
            }
            Op::Split { id, at, new_id } => self.split(self.find(&id)?, at.into(), &new_id)?,
            Op::Trim {
                id,
                start,
                end,
                ripple,
            } => self.shorten(&id, Some((start, end)), ripple)?,
            Op::Remove { id, ripple } => self.shorten(&id, None, ripple)?,
            Op::Slip { id, delta, rejoin } => {
                let index = self.find(&id)?;
                if let Some(name) = rejoin {
                    let i = self.find(&name)?;
                    let (a, b) = (&self.clips[index], &self.clips[i]);
                    let frozen = |c: &Value| -> Result<bool> {
                        Ok(c.get("speed")
                            .map(fraction)
                            .transpose()?
                            .is_some_and(|(n, _)| n == 0))
                    };
                    ensure!(
                        frozen(a)?
                            && !frozen(b)?
                            && end(a) == at(b)
                            && a["track"] == b["track"]
                            && a["src"] == b["src"],
                        "rejoin requires a freeze followed by moving footage on the same track and source"
                    );
                    source_shift(&mut self.clips[i], delta.into())?;
                }
                source_shift(&mut self.clips[index], delta.into())?;
            }
            Op::Roll { left, right, delta } => {
                let (l, r) = (self.find(&left)?, self.find(&right)?);
                let (a, b) = (&self.clips[l], &self.clips[r]);
                ensure!(
                    a["track"] == b["track"] && end(a) == at(b),
                    "roll requires adjacent clips"
                );
                self.edges(l, r, delta.into())?;
            }
            Op::Slide { id, delta } => {
                let i = self.find(&id)?;
                let center = &self.clips[i];
                let neighbor = |left: bool| -> Result<usize> {
                    let mut hits = self.clips.iter().enumerate().filter(|(_, c)| {
                        c["track"] == center["track"]
                            && if left {
                                end(c) == at(center)
                            } else {
                                at(c) == end(center)
                            }
                    });
                    let (index, _) = hits.next().context("slide requires adjacent neighbors")?;
                    ensure!(hits.next().is_none(), "ambiguous neighbor");
                    Ok(index)
                };
                self.edges(neighbor(true)?, neighbor(false)?, delta.into())?;
                reposition(&mut self.clips[i], delta.into())?;
            }
            Op::Marker {
                name,
                at,
                clip,
                edge,
                offset,
            } => {
                identifier(&name)?;
                let marker = match (at, clip) {
                    (Some(frame), None) if edge.is_none() && offset.is_none() => json!(frame),
                    (None, Some(clip)) => {
                        identifier(&clip)?;
                        let edge = edge.as_deref().unwrap_or("start");
                        ensure!(matches!(edge, "start" | "end"), "unknown marker edge");
                        json!({"clip":clip,"edge":edge,"offset":offset.unwrap_or(0)})
                    }
                    _ => bail!("marker requires at or a clip binding"),
                };
                self.markers.get_or_insert_default().insert(name, marker);
            }
            Op::Unmarker { name } => {
                self.markers
                    .as_mut()
                    .and_then(|m| m.remove(&name))
                    .context("unknown marker")?;
            }
            Op::Media {
                id,
                path,
                source,
                kind,
            } => {
                identifier(&id)?;
                let value = match (path, source, kind.as_deref()) {
                    (Some(path), None, None | Some("comp")) if !path.trim().is_empty() => {
                        if kind.is_some() || path.to_ascii_lowercase().ends_with(".json") {
                            json!({"type":"comp","path":path})
                        } else {
                            json!(path)
                        }
                    }
                    (None, Some(source), None)
                        if matches!(
                            source["type"].as_str(),
                            Some("image_sequence" | "exr_sequence")
                        ) =>
                    {
                        source
                    }
                    _ => bail!("media requires path, comp link, or sequence source"),
                };
                self.media.insert(id, value);
            }
            Op::Group { id, group } => {
                identifier(&id)?;
                ensure!(group.is_object(), "group requires an object");
                self.settings
                    .entry("groups".to_owned())
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .context("invalid groups")?
                    .insert(id, group);
            }
            Op::Ungroup { id } => {
                self.settings
                    .get_mut("groups")
                    .and_then(Value::as_object_mut)
                    .and_then(|g| g.remove(&id))
                    .context("unknown group")?;
            }
            Op::Generate { id, source } => {
                identifier(&id)?;
                ensure!(source.is_object(), "generate requires an object source");
                self.media.insert(id, source);
            }
            Op::Unmedia { id } => {
                self.media.remove(&id).context("unknown media")?;
            }
            Op::Shutter { degrees, samples } => match (degrees, samples) {
                (Some(d @ 0..=360), Some(s @ 1..=16)) => {
                    self.settings.insert("shutter_deg".into(), json!(d));
                    self.settings.insert("shutter_samples".into(), json!(s));
                }
                (None, None) => {
                    self.settings.remove("shutter_deg");
                    self.settings.remove("shutter_samples");
                }
                _ => bail!("shutter needs degrees 0..360 and samples 1..16"),
            },
            Op::Guard { .. } | Op::Delta { .. } => unreachable!("handled in batch"),
        }
        Ok(())
    }
}

// The serialized map order is canonical. A delta can remove optional fields
// introduced by set/marker without replacing an entire authored clip.
fn restore_keys(record: &mut Value, fields: Value, marker: bool) -> Result<()> {
    let keys = fields
        .as_object()
        .filter(|v| !v.is_empty())
        .context("empty key delta")?;
    let target = record
        .as_object_mut()
        .context("expected an object binding")?;
    for (key, pos) in keys {
        ensure!(
            pos.is_null()
                && if marker {
                    matches!(key.as_str(), "edge" | "offset")
                } else {
                    !matches!(
                        key.as_str(),
                        "id" | "src" | "track" | "at" | "duration" | "in"
                    )
                },
            "only optional field removal is supported in key deltas"
        );
        target.remove(key).context("unknown delta field")?;
    }
    Ok(())
}

fn fields(before: &Value, after: &Value) -> Value {
    let mut result = json!({});
    for key in [before, after]
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|obj| obj.keys())
    {
        if before.get(key) != after.get(key) {
            result[key] = json!([before[key], after[key]]);
        }
    }
    result
}

impl Project {
    fn index(&self) -> BTreeMap<&str, &Value> {
        self.clips.iter().map(|c| (id(c), c)).collect()
    }

    fn marker_frames(&self) -> Result<Value> {
        let clips = self.index();
        let mut frames = json!({});
        for (name, marker) in self.markers.iter().flatten() {
            let frame = if marker.is_object() {
                let key = marker["clip"].as_str().context("invalid marker binding")?;
                let c = clips
                    .get(key)
                    .with_context(|| format!("marker {name} references unknown clip {key}"))?;
                let edge = if marker["edge"] == "end" {
                    end(c)
                } else {
                    at(c)
                };
                edge.checked_add(marker["offset"].as_i64().unwrap_or(0))
                    .context("marker overflow")?
            } else {
                marker.as_i64().context("expected a marker frame")?
            };
            frames[name] = json!(u32::try_from(frame)?);
        }
        Ok(frames)
    }

    fn bindings(&self) -> Value {
        let mut bindings = json!({});
        for (name, marker) in self.markers.iter().flatten() {
            if marker.is_object() {
                bindings[name] = json!({"clip":marker["clip"],
                    "edge":marker["edge"].as_str().unwrap_or("start"),
                    "offset":marker["offset"].as_i64().unwrap_or(0)});
            }
        }
        bindings
    }

    fn changes(&self, next: &Self) -> Result<Value> {
        let old = self.index();
        let new = next.index();
        let added: Vec<_> = new.keys().filter(|id| !old.contains_key(**id)).collect();
        let removed: Vec<_> = old.keys().filter(|id| !new.contains_key(**id)).collect();
        let media = fields(&json!(self.media), &json!(next.media));
        let project = fields(&json!(self.settings), &json!(next.settings));
        let markers = fields(&self.marker_frames()?, &next.marker_frames()?);
        let mut changed = json!({});
        let mut spans = vec![];
        let ids: BTreeSet<_> = old.keys().chain(new.keys()).copied().collect();
        for key in ids {
            let (a, b) = (old.get(key), new.get(key));
            if let (Some(a), Some(b)) = (a, b)
                && a != b
            {
                changed[key] = fields(a, b);
            }
            // Conservatively invalidate both complete spans. Marker-only
            // changes leave every renderable frame valid.
            for c in [a, b].into_iter().flatten() {
                if a != b || project != json!({}) || media.get(c["src"].as_str().unwrap()).is_some()
                {
                    spans.push([at(c), end(c)]);
                }
            }
        }
        spans.sort_unstable();
        let mut dirty: Vec<[i64; 2]> = vec![];
        for [l, r] in spans {
            if let Some(last) = dirty.last_mut()
                && last[1] >= l
            {
                last[1] = last[1].max(r);
            } else {
                dirty.push([l, r]);
            }
        }
        let mut summary = json!({"added":added,"removed":removed,"changed":changed,
            "media":media,"markers":markers,"project":project,"dirty":dirty});
        let bindings = fields(&self.bindings(), &next.bindings());
        if bindings != json!({}) {
            summary["bindings"] = bindings;
        }
        Ok(summary)
    }

    fn inverse(&self, next: &Self, revision: &str) -> Result<Vec<Value>> {
        let mut undo = vec![json!({"op":"guard","revision":revision})];
        let mut delta = json!({"op":"delta"});
        let empty = serde_json::Map::new();
        let a = self
            .settings
            .get("groups")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let b = next
            .settings
            .get("groups")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        for name in b.keys().filter(|name| !a.contains_key(*name)) {
            undo.push(json!({"op":"ungroup","id":name}));
        }
        for (name, value) in a {
            if Some(value) != b.get(name) {
                undo.push(json!({"op":"group","id":name,"group":value}));
            }
        }
        if !self.settings.contains_key("groups") && next.settings.contains_key("groups") {
            delta["group_map"] = json!(false);
        }
        if self.settings.get("shutter_deg") != next.settings.get("shutter_deg")
            || self.settings.get("shutter_samples") != next.settings.get("shutter_samples")
        {
            undo.push(if let Some(degrees) = self.settings.get("shutter_deg") {
                json!({"op":"shutter","degrees":degrees,"samples":self.settings["shutter_samples"]})
            } else {
                json!({"op":"shutter"})
            });
        }
        for (name, source) in &self.media {
            if next.media.get(name) == Some(source) {
                continue;
            }
            undo.push(if source.is_string() {
                json!({"op":"media","id":name,"path":source})
            } else if source["type"] == "comp" {
                json!({"op":"media","id":name,"type":"comp","path":source["path"]})
            } else if matches!(
                source["type"].as_str(),
                Some("exr_sequence" | "image_sequence")
            ) {
                json!({"op":"media","id":name,"source":source})
            } else {
                json!({"op":"generate","id":name,"source":source})
            });
        }
        let old = self.index();
        let new = next.index();
        for key in new.keys().filter(|key| !old.contains_key(**key)) {
            undo.push(json!({"op":"remove","id":key}));
        }
        let mut order: Vec<_> = next
            .clips
            .iter()
            .map(id)
            .filter(|key| old.contains_key(key))
            .collect();
        for c in &self.clips {
            let key = id(c);
            let Some(current) = new.get(key) else {
                undo.push(json!({"op":"add","clip":c}));
                order.push(key);
                continue;
            };
            let mut set = json!({});
            for field in fields(c, current).as_object().unwrap().keys() {
                if let Some(original) = c.get(field) {
                    set[field] = original.clone();
                } else {
                    delta["clip_keys"][key][field] = Value::Null;
                }
            }
            if set != json!({}) {
                undo.push(json!({"op":"set","id":key,"fields":set}));
            }
        }
        if !order.into_iter().eq(self.clips.iter().map(id)) {
            for (index, c) in self.clips.iter().enumerate() {
                delta["clip_order"][id(c)] = json!(index);
            }
        }
        for name in next
            .media
            .keys()
            .filter(|key| !self.media.contains_key(*key))
        {
            undo.push(json!({"op":"unmedia","id":name}));
        }
        for (name, _) in next.markers.iter().flatten() {
            if self.markers.as_ref().is_none_or(|m| !m.contains_key(name)) {
                undo.push(json!({"op":"unmarker","name":name}));
            }
        }
        for (name, binding) in self.markers.iter().flatten() {
            if next.markers.as_ref().and_then(|m| m.get(name)) == Some(binding) {
                continue;
            }
            let mut marker = json!({"op":"marker","name":name});
            if let Some(map) = binding.as_object() {
                marker.as_object_mut().unwrap().extend(map.clone());
                for field in ["edge", "offset"] {
                    if !map.contains_key(field) {
                        delta["marker_keys"][name][field] = Value::Null;
                    }
                }
            } else {
                marker["at"] = binding.clone();
            }
            undo.push(marker);
        }
        if self.markers.is_none() && next.markers.is_some() {
            delta["marker_map"] = json!(false);
        }
        if self.markers.as_ref().is_some_and(BTreeMap::is_empty) && next.markers.is_none() {
            delta["marker_map"] = json!(true);
        }
        if delta.as_object().unwrap().len() > 1 {
            undo.push(delta);
        }
        let mut check = next.clone();
        check.copied_bytes = 0;
        check.apply(undo.clone(), revision)?;
        ensure!(
            serde_json::to_value(&check)? == serde_json::to_value(self)?,
            "could not invert this batch"
        );
        Ok(undo)
    }

    fn relocate(&mut self, base: &Path) -> Result<()> {
        let change = |v: &mut Value| -> Result<()> {
            let path = Path::new(v.as_str().context("expected media path")?);
            if path.is_relative() && !base.as_os_str().is_empty() {
                let joined = base.join(path);
                let text = joined.to_str().context("expected UTF-8 media path")?;
                *v = json!(if cfg!(windows) {
                    text.replace('\\', "/")
                } else {
                    text.to_owned()
                });
            }
            Ok(())
        };
        for clip in &mut self.clips {
            if let Some(pin) = clip.get_mut("pin") {
                change(&mut pin["path"])?;
            }
        }
        for asset in self.media.values_mut() {
            if asset.is_string() {
                change(asset)?;
            } else if asset["type"] == "comp" {
                change(&mut asset["path"])?;
            } else if crate::plate::custom_font(asset).is_some() {
                change(&mut asset["font"])?;
            } else if matches!(
                asset["type"].as_str(),
                Some("image_sequence" | "exr_sequence")
            ) {
                if let Some(pattern) = asset.get_mut("pattern") {
                    change(pattern)?;
                } else {
                    for file in asset["files"]
                        .as_array_mut()
                        .context("missing sequence files")?
                    {
                        change(file)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn validate(&self, path: &Path) -> Result<()> {
        let mut raw = serde_json::to_value(self)?;
        let header = raw.as_object_mut().unwrap();
        let [w, h] =
            serde_json::from_value::<[u32; 2]>(header.remove("size").context("missing size")?)?;
        ensure!(
            u64::from(w) * u64::from(h) <= 33_554_432,
            "invalid project size"
        );
        match (
            header.remove("shutter_deg"),
            header.remove("shutter_samples"),
        ) {
            (None, None) => {}
            (Some(d), Some(s))
                if d.as_u64().is_some_and(|n| n <= 360)
                    && s.as_u64().is_some_and(|n| (1..=16).contains(&n)) => {}
            _ => bail!("invalid shutter"),
        }
        // An empty bin is editable but has nothing to render. Give the
        // validator a temporary solid while it checks media and clocks.
        if self.clips.is_empty() {
            self.marker_frames()?;
            let mut name = "empty".to_owned();
            while self.media.contains_key(&name) {
                name.push('_');
            }
            raw["media"][&name] = json!({"type":"solid"});
            raw["clips"] = json!([{"id":"empty","src":name,"track":0,"at":0,"in":0,"duration":1}]);
        }
        let doc: Document = serde_json::from_value(raw)?;
        let mut film = doc.compile(path, [w, h], false)?;
        let mut args = crate::Args::try_parse_from(["ironshot"])?;
        args.project = Some(path.to_owned());
        args.width = w;
        args.height = h;
        film.as_object_mut().unwrap().remove("markers");
        crate::project::Edit::load(path, &args, w as f32 / h as f32, false, film)?;
        Ok(())
    }
}

// A dry run must rebase media exactly like a save, even if the destination
// folder has not been created. Canonicalize the existing prefix on both paths.
fn output_directory(mut dir: &Path) -> Result<PathBuf> {
    let mut suffix = vec![];
    while !dir.exists() {
        suffix.push(dir.file_name().context("cannot resolve output directory")?);
        dir = parent(dir);
    }
    let mut resolved = dir.canonicalize()?;
    for name in suffix.into_iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}

impl Apply {
    pub(super) fn run(self) -> Result<()> {
        let raw = read(fs::File::open(&self.file)?)?;
        let base = revision(&raw);
        ensure!(
            self.base.as_ref().is_none_or(|expected| *expected == base),
            "stale revision: expected {base}"
        );
        let mut before = Project::parse(&raw)?;
        let mut next = before.clone();
        next.apply(operations(&self.ops)?, &base)?;
        next.validate(&self.file)
            .context("invalid edited project")?;
        let changes = before.changes(&next)?;
        if let Some(output) = &self.output {
            let destination = output_directory(parent(output))?;
            let prefix = relative_base(&parent(&self.file).canonicalize()?, &destination);
            next.relocate(&prefix)?;
            if self.with_undo {
                before.relocate(&prefix)?;
            }
        }
        let doc = serde_json::to_value(&next)?;
        let rev = revision(&doc);
        let mut reply = json!({"ok":true,"base":base,"revision":rev,"changes":changes,
            "dry_run":self.dry_run,"rate":doc["rate"],"size":doc["size"],
            "clips":next.clips.len(),"frames":next.clips.iter().map(end).max().unwrap_or(0),
            "markers":next.marker_frames()?});
        if self.with_undo {
            reply["undo"] = json!(before.inverse(&next, &rev)?);
        }
        if !self.dry_run {
            let output = self.output.context("provide --out or use --dry-run")?;
            let mut written = serde_json::to_vec_pretty(&doc)?;
            written.push(b'\n');
            ensure!(
                written.len() as u64 <= MAX_BYTES,
                "edited project exceeds 16 MiB"
            );
            fs::create_dir_all(parent(&output))?;
            let mut temp = tempfile::NamedTempFile::new_in(parent(&output))?;
            temp.write_all(&written)?;
            temp.as_file().sync_all()?;
            // Refuse a stale batch if the input changed while we examined assets.
            ensure!(
                revision(&read(fs::File::open(&self.file)?)?) == base,
                "input changed during apply"
            );
            temp.persist_noclobber(&output)
                .with_context(|| format!("creating {} without overwriting", output.display()))?;
            reply["out"] = json!(output);
        }
        if !self.compact {
            reply["project"] = doc;
        }
        println!("{reply}");
        Ok(())
    }
}

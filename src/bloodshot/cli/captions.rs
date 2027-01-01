//! Plan editable v1 text and backing clips on the project's rational clock.
use super::{ops, parent};
use crate::{
    bloodshot::{identifier, prepare, rate},
    plate::TextPlate,
};
use anyhow::{Context, Result, ensure};
use ironshot::{animation::FrameRate, glam::Vec2};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, clap::Args)]
pub(crate) struct Options {
    /// Bloodshot v1 project.
    file: PathBuf,
    /// Numbered SRT or JSON transcript with timed words.
    #[arg(long)]
    input: PathBuf,
    /// Prefix for generated clip and media IDs.
    #[arg(long, default_value = "cc")]
    prefix: String,
    /// Caption track. Backings use the track below this one.
    #[arg(long, default_value_t = 2)]
    track: u16,
    /// Text size in project pixels.
    #[arg(long,default_value_t=54,value_parser=clap::value_parser!(u16).range(6..=256))]
    size: u16,
    /// Optional even-aligned caption box in canvas pixels.
    #[arg(long,num_args=4,value_names=["X","Y","W","H"])]
    rect: Vec<u32>,
    /// Add a rounded dark backing behind each caption.
    #[arg(long)]
    plate: bool,
    /// Highlight active words on the next higher track (#RRGGBB).
    #[arg(long)]
    active_color: Option<String>,
    /// Trim input to the visible cut before grouping words.
    #[arg(long)]
    clip_to_cut: bool,
    /// Update matching generated caption IDs.
    #[arg(long)]
    update: bool,
    /// Print just the guarded array of project apply operations.
    #[arg(long)]
    emit_ops: bool,
    /// Commit the plan to a new project file.
    #[arg(
        short,
        long = "out",
        visible_alias = "output",
        conflicts_with = "emit_ops"
    )]
    output: Option<PathBuf>,
    #[arg(long, hide = true)]
    json: bool,
}

const SECOND: i128 = 1_000_000_000_000_000_000;
type Rect = [u32; 4];

// Parsing through f64 would send 0.100000000000000001 backwards one
// frame at 30 fps. Keep the original decimal token until quantization.
fn decimal(raw: &RawValue) -> Result<i128> {
    let (mantissa, exp) = raw.get().split_once(['e', 'E']).unwrap_or((raw.get(), "0"));
    let (whole, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let places = i64::from(exp.parse::<i32>()?) + 18 - frac.len() as i64;
    ensure!(places >= 0, "expected at most 18 decimal places");
    let digits = format!("{whole}{frac}")
        .parse::<i128>()
        .context("expected numeric seconds")?;
    if digits == 0 {
        return Ok(0);
    }
    ensure!(places <= 23, "time outside 24 hours");
    digits
        .checked_mul(10i128.pow(places as u32))
        .context("time overflow")
}

fn stamp(s: &str) -> Result<i128> {
    let sign = if s.starts_with('-') { -1 } else { 1 };
    let s = s.strip_prefix('-').unwrap_or(s);
    ensure!(
        s.len() == 12
            && s.bytes().enumerate().all(|(i, b)| match i {
                2 | 5 => b == b':',
                8 => b == b',',
                _ => b.is_ascii_digit(),
            }),
        "expected HH:MM:SS,mmm"
    );
    let h = s[..2].parse::<i128>()?;
    let m = s[3..5].parse::<i128>()?;
    let sec = s[6..8].parse::<i128>()?;
    let ms = s[9..].parse::<i128>()?;
    ensure!(m < 60 && sec < 60, "invalid SRT timestamp");
    Ok(sign * ((h * 3600 + m * 60 + sec) * 1000 + ms) * (SECOND / 1000))
}

// Return the byte extent of known formatting tags and whether to insert
// a line break. Unknown tags and literal comparisons remain in the text.
fn tag(s: &str) -> Option<(usize, bool)> {
    if let Some(rest) = s.strip_prefix("{\\") {
        let n = rest.find(['{', '}'])?;
        return (rest.as_bytes()[n] == b'}').then_some((n + 3, false));
    }
    let rest = s.strip_prefix('<')?;
    let name = rest.strip_prefix('/').unwrap_or(rest);
    let n = name.bytes().take_while(u8::is_ascii_alphabetic).count();
    if !(1..=4).contains(&n) {
        return None;
    }
    let end = name[n..].trim_start_matches([' ', '\t']);
    let len = |end: &str| s.len() - end.len() + 1;
    match name[..n].to_ascii_lowercase().as_str() {
        "i" | "b" | "u" | "s" | "font" if end.starts_with('>') => Some((len(end), false)),
        "br" if !rest.starts_with('/') => {
            let end = end
                .strip_prefix('/')
                .unwrap_or(end)
                .trim_start_matches([' ', '\t']);
            end.starts_with('>').then_some((len(end), true))
        }
        "font" if !rest.starts_with('/') && end.len() < name.len() - n => {
            let mut quote = None;
            for (i, b) in end.bytes().enumerate() {
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else {
                    match b {
                        b'<' => break,
                        b'>' => return Some((len(end) + i, false)),
                        b'\'' | b'"' => quote = Some(b),
                        _ => {}
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn clean(mut line: &str) -> String {
    let mut out = String::new();
    while let Some(ch) = line.chars().next() {
        if let Some((bytes, br)) = tag(line) {
            if br {
                out.push('\n');
            }
            line = &line[bytes..];
        } else {
            out.push(ch);
            line = &line[ch.len_utf8()..];
        }
    }
    out
}

struct Cue {
    key: String,
    start: i128,
    end: i128,
    text: String,
    spans: Vec<(i128, i128, usize)>,
}

fn srt(text: &str) -> Result<Vec<Cue>> {
    let mut cues = vec![];
    let mut seen = BTreeSet::new();
    let mut lines = text.lines().map(str::trim).peekable();
    while let Some(first) = lines.next() {
        if first.is_empty() {
            continue;
        }
        ensure!(cues.len() < 2000, "expected at most 2000 cues");
        ensure!(
            first.len() <= 12 && first.bytes().all(|b| b.is_ascii_digit()),
            "expected numbered SRT cue"
        );
        let key = format!("s{:04}", first.parse::<u64>()?);
        ensure!(seen.insert(key.clone()), "duplicate caption ID {key}");
        let (a, b) = lines
            .next()
            .and_then(|s| s.split_once("-->"))
            .context("expected start --> end")?;
        let mut body = vec![];
        while let Some(line) = lines.next_if(|s| !s.is_empty()) {
            body.extend(
                clean(line)
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            );
        }
        ensure!(!body.is_empty(), "{key}: missing caption text");
        cues.push(Cue {
            key,
            start: stamp(a.trim())?,
            end: stamp(b.trim())?,
            text: body.join("\n"),
            spans: vec![],
        });
    }
    Ok(cues)
}

fn words(text: &str) -> Result<Vec<Cue>> {
    #[derive(Deserialize)]
    struct Transcript<'a> {
        #[serde(borrow)]
        words: Vec<Word<'a>>,
    }
    #[derive(Deserialize)]
    struct Word<'a> {
        text: String,
        #[serde(borrow)]
        start: &'a RawValue,
        #[serde(borrow)]
        end: &'a RawValue,
    }
    let transcript: Transcript = serde_json::from_str(text).context("expected a words array")?;
    ensure!(
        (1..=20_000).contains(&transcript.words.len()),
        "expected 1..20000 timed words"
    );
    transcript
        .words
        .into_iter()
        .enumerate()
        .map(|(i, w)| {
            ensure!(
                w.text.split_whitespace().count() == 1,
                "words[{i}] needs one word"
            );
            Ok(Cue {
                key: format!("w{:04}", i + 1),
                start: decimal(w.start)?,
                end: decimal(w.end)?,
                text: w.text.trim().to_owned(),
                spans: vec![],
            })
        })
        .collect()
}

// One tick clock represents exact decimal seconds and whole project frames.
struct Clock {
    second: i128,
    frame: i128,
    limit: u32,
}
impl Clock {
    fn new(rate: FrameRate, limit: u32) -> Self {
        Self {
            second: SECOND * i128::from(rate.numerator()),
            frame: SECOND * i128::from(rate.denominator()),
            limit,
        }
    }
    fn sample(&self, time: i128) -> u32 {
        ((time + self.frame - 1) / self.frame) as u32
    }
    fn normalize(
        &self,
        items: &mut Vec<Cue>,
        clip: bool,
        transcript: bool,
    ) -> Result<Option<Value>> {
        let mut previous = if clip { -86_400 * SECOND } else { 0 };
        for cue in &mut *items {
            ensure!(
                previous <= cue.start && cue.start < cue.end && cue.end <= 86_400 * SECOND,
                "{}: empty, overlapping, out-of-order or out-of-range time",
                cue.key
            );
            previous = cue.end;
            cue.start *= self.second / SECOND;
            cue.end *= self.second / SECOND;
        }
        if !clip {
            return Ok(None);
        }
        let total = items.len();
        let limit = i128::from(self.limit) * self.frame;
        let mut shortened = 0;
        items.retain_mut(|c| {
            if c.end <= 0 || c.start > limit - self.frame {
                return false;
            }
            if c.start < 0 || c.end > limit {
                shortened += 1;
            }
            c.start = c.start.max(0);
            c.end = c.end.min(limit);
            true
        });
        ensure!(!items.is_empty(), "no captions intersect the project");
        Ok(Some(
            json!({"unit":if transcript{"words"}else{"cues"},"cut_frames":self.limit,
            "input":total,"kept":items.len(),"dropped":total-items.len(),"shortened":shortened}),
        ))
    }
    fn phrases(&self, words: &[Cue]) -> Vec<Cue> {
        let mut cues = vec![];
        let sentence = |i: usize| words[i].text.ends_with(['.', '!', '?']);
        let mut i = 0;
        while i < words.len() {
            let mut j = i + 1;
            while j < words.len() {
                if sentence(j - 1) || words[j].start - words[j - 1].end >= self.second * 2 / 5 {
                    break;
                }
                if j - i >= 9 || words[j].end - words[i].start > self.second * 18 / 5 {
                    if let Some(stop) = (i + 3..=j)
                        .rev()
                        .find(|k| words[k - 1].text.ends_with([',', ';', ':']))
                    {
                        j = stop;
                    } else if j - i >= 5 && (j + 1 == words.len() || sentence(j)) {
                        j -= 2;
                    }
                    break;
                }
                j += 1;
            }
            let mut parts: Vec<String> = vec![];
            let mut spans = vec![];
            for w in &words[i..j] {
                if let Some(last) = parts.last_mut()
                    && w.text.starts_with([',', '.', ';', ':', '!', '?'])
                {
                    last.push_str(&w.text);
                } else {
                    parts.push(w.text.clone());
                }
                spans.push((w.start, w.end, parts.len() - 1));
            }
            cues.push(Cue {
                key: words[i].key.clone(),
                start: words[i].start,
                end: words[j - 1].end,
                text: parts.join(" "),
                spans,
            });
            i = j;
        }
        cues
    }
}

fn even(n: f64) -> u32 {
    2 * (n / 2.).round_ties_even() as u32
}
fn caption_box([cw, ch]: [u32; 2], size: u16, rect: &[u32]) -> Result<Rect> {
    if !rect.is_empty() {
        let [x, y, w, h]: Rect = rect.try_into()?;
        ensure!(
            rect.iter().all(|v| v % 2 == 0)
                && w > 4
                && h > 4
                && x <= cw
                && y <= ch
                && w <= cw - x
                && h <= ch - y,
            "use an even rectangle inside the canvas with a 2 px inset"
        );
        return Ok([x, y, w, h]);
    }
    let x = even(cw as f64 * 0.08);
    let height = even(f64::from(size) * 2.85);
    let margin = even(ch as f64 * if ch > cw { 0.16 } else { 0.08 });
    let y = ch
        .checked_sub(margin + height)
        .context("caption box exceeds canvas height; reduce --size")?;
    Ok([x, y, cw - 2 * x, height])
}
fn source(text: &str, size: u16, custom: bool) -> Value {
    let mut src =
        json!({"type":"text","text":text,"size":size,"weight":"semibold","color":"#FFFFFF"});
    if custom {
        src["align"] = json!("center");
        src["valign"] = json!("center");
    }
    src
}

struct Layout {
    font: TextPlate,
    cache: BTreeMap<String, Vec2>,
}
impl Layout {
    fn new(size: u16, base: &Path) -> Result<Self> {
        Ok(Self {
            font: TextPlate::new(source("M", size, false), base)?,
            cache: BTreeMap::new(),
        })
    }
    fn measure(&mut self, text: &str) -> Result<Vec2> {
        if let Some(m) = self.cache.get(text) {
            return Ok(*m);
        }
        ensure!(
            self.cache.len() < 8192,
            "more than 8192 distinct caption measurements"
        );
        let m = self.font.measure(text)?;
        self.cache.insert(text.to_owned(), m);
        Ok(m)
    }
    fn fit(&mut self, text: &str, [_, _, w, h]: Rect) -> Result<String> {
        ensure!(
            text.len() <= 2048
                && text.lines().count() <= 2
                && !text.chars().any(|c| c != '\n' && c.is_control()),
            "expected one or two lines up to 2048 UTF-8 bytes"
        );
        let max = Vec2::new((w - 4) as f32, (h - 4) as f32);
        if self.measure(text)?.cmple(max).all() {
            return Ok(text.to_owned());
        }
        let mut best = None;
        let mut imbalance = f32::INFINITY;
        if !text.contains('\n') && self.font.line_height() * 2. <= max.y {
            for (i, _) in text.match_indices(' ') {
                let (left, right) = (text[..i].trim_end(), text[i + 1..].trim_start());
                if left.is_empty() || right.is_empty() {
                    continue;
                }
                let a = self.measure(left)?.x;
                let b = self.measure(right)?.x;
                if a.max(b) <= max.x && (a - b).abs() < imbalance {
                    imbalance = (a - b).abs();
                    best = Some(format!("{left}\n{right}"));
                }
            }
        }
        best.context("caption overflows; split the cue or reduce --size")
    }
    fn backing(
        &mut self,
        label: &str,
        size: u16,
        [x, y, w, h]: Rect,
        custom: bool,
        canvas: [u32; 2],
    ) -> Result<Rect> {
        let m = self.measure(label)?;
        let width =
            even(f64::from(m.x) + f64::from(size)).min(if custom { w - 4 } else { canvas[0] });
        let height = even(f64::from(size) * (0.55 + label.lines().count() as f64 * 16. / 13.))
            .min(if custom { h - 4 } else { canvas[1] });
        let left = even(f64::from(x) + (f64::from(w) - f64::from(width)) * 0.5);
        let top = even(f64::from(y) + (f64::from(h) - f64::from(height)) * 0.5);
        ensure!(
            top + height <= canvas[1] && left + width <= canvas[0],
            "caption backing exceeds canvas"
        );
        Ok([left, top, width, height])
    }
    fn boxes(&mut self, label: &str, [x, y, w, h]: Rect) -> Result<Vec<[f32; 3]>> {
        let mut boxes = vec![];
        let rows = label.lines().count() as f32;
        for (row, line) in label.lines().enumerate() {
            let width = self.measure(line)?.x;
            let left = x as f32 + (w as f32 - width) * 0.5;
            let center = y as f32
                + h as f32 * 0.5
                + (row as f32 - (rows - 1.) * 0.5) * self.font.line_height();
            let mut cuts = vec![left - 3.];
            for (i, _) in line.match_indices(' ') {
                let before = self.measure(&line[..i])?.x;
                let after = self.measure(&line[i + 1..])?.x;
                cuts.push(left + (before + width - after) * 0.5);
            }
            cuts.push(left + width + 3.);
            for pair in cuts.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                ensure!(a < b, "cannot isolate words; omit --active-color");
                boxes.push(
                    [(a + b) * 0.5, center, (b - a) * 0.5].map(|v| (v * 1000.).round() / 1000.),
                );
            }
        }
        Ok(boxes)
    }
    fn accent(
        &mut self,
        cue: &Cue,
        label: &str,
        rect: Rect,
        clock: &Clock,
        mut clip: Value,
    ) -> Result<(Value, usize)> {
        use unicode_bidi::{BidiClass::*, bidi_class};
        ensure!(
            !label.chars().any(|c| matches!(
                bidi_class(c),
                R | AL | RLE | RLO | RLI | LRE | LRO | LRI | FSI | PDI | PDF | BN
            ) || c == '\u{200e}'),
            "--active-color requires left-to-right words without format controls"
        );
        let boxes = self.boxes(label, rect)?;
        let mut positions = vec![];
        let mut opacity = BTreeMap::from([(0, 0)]);
        let offset = clock.sample(cue.start);
        for &(start, end, index) in &cue.spans {
            let a = clock.sample(start) - offset;
            let b = clock.sample(end) - offset;
            if a == b {
                continue;
            }
            positions.push((a, *boxes.get(index).context("cannot isolate words")?));
            opacity.insert(a, 1);
            opacity.insert(b, 0);
        }
        ensure!(
            !positions.is_empty(),
            "no frame samples a word; omit --active-color"
        );
        let mut mask =
            json!({"type":"mask","shape":"rounded_box","half_height":self.font.line_height()/2.});
        for (i, k) in ["center_x", "center_y", "half_width"].iter().enumerate() {
            mask[*k] = holds(positions.iter().map(|(t, point)| (*t, point[i])));
        }
        let id = format!("{}.accent", clip["id"].as_str().unwrap());
        clip["id"] = json!(id);
        clip["src"] = json!(format!("{id}.text"));
        clip["track"] = json!(clip["track"].as_u64().unwrap() + 1);
        clip["effects"] = json!([mask]);
        clip["transform"] = json!({"opacity":holds(opacity)});
        Ok((clip, positions.len()))
    }
}

fn holds<T: serde::Serialize + PartialEq>(pairs: impl IntoIterator<Item = (u32, T)>) -> Value {
    let mut keys = vec![];
    let mut previous = None;
    for (at, v) in pairs {
        if previous.as_ref() != Some(&v) {
            keys.push(json!({"at":at,"value":v,"ease":"hold"}));
            previous = Some(v);
        }
    }
    Value::Array(keys)
}

struct Plan {
    media: Vec<(String, Value)>,
    clips: Vec<Value>,
}
impl Plan {
    fn operations(&self, doc: &Value, opt: &Options, canvas: [u32; 2]) -> Result<Vec<Value>> {
        let mut result = vec![json!({"op":"guard","revision":ops::revision(doc)})];
        let mut existing = BTreeMap::new();
        let mut uses = BTreeMap::new();
        for clip in doc["clips"].as_array().context("expected v1 clips")? {
            existing.insert(clip["id"].as_str().context("missing clip ID")?, clip);
            *uses
                .entry(clip["src"].as_str().context("missing source")?)
                .or_insert(0usize) += 1;
        }
        let plate = format!("{}.plate", opt.prefix);
        for (key, src) in &self.media {
            if let Some(old) = doc["media"].get(key) {
                ensure!(
                    opt.update,
                    "{key} already in use; change --prefix or use --update"
                );
                if key == &plate {
                    ensure!(
                        old == src
                            && self.clips.iter().any(|c| c["src"] == plate
                                && existing.contains_key(c["id"].as_str().unwrap())),
                        "backing media already in use"
                    );
                } else {
                    let id = key.strip_suffix(".text").unwrap();
                    ensure!(
                        uses.get(key.as_str()) == Some(&1)
                            && existing.get(id).is_some_and(|c| c["src"] == *key),
                        "{key}: expected unshared caption source"
                    );
                    let custom = old.get("align").is_some();
                    ensure!(
                        !custom || !opt.rect.is_empty(),
                        "repeat --rect to update custom captions"
                    );
                    let text = old["text"].as_str().context("invalid prior caption")?;
                    let size = serde_json::from_value::<u16>(old["size"].clone())?;
                    let mut expected = source(text, size, custom);
                    if id.ends_with(".accent") {
                        expected["color"] = old["color"].clone();
                    }
                    ensure!(old == &expected, "{key}: previous caption style was edited");
                }
            }
            if doc["media"][key] != *src {
                result.push(json!({"op":"generate","id":key,"source":src}));
            }
        }
        for c in &self.clips {
            let id = c["id"].as_str().unwrap();
            if let Some(old) = existing.get(id).copied() {
                let src = c["src"].as_str().unwrap();
                ensure!(
                    opt.update
                        && old["src"] == src
                        && old["track"] == c["track"]
                        && old["in"] == 0
                        && doc["media"].get(src).is_some(),
                    "{id}: not a caption on this track"
                );
                let mut allowed = vec!["at", "duration", "rect"];
                if id.ends_with(".accent") {
                    allowed.extend(["effects", "transform"]);
                    ensure!(
                        old["effects"].as_array().is_some_and(|e| e.len() == 1)
                            && old["effects"][0]["type"] == "mask"
                            && old["effects"][0]["shape"] == "rounded_box"
                            && old["transform"]
                                .as_object()
                                .is_some_and(|m| m.len() == 1 && m.contains_key("opacity")),
                        "{id}: edited highlight"
                    );
                } else if let Some(key) = id.strip_suffix(".bg") {
                    let main = existing.get(key).context("unrelated backing")?;
                    ensure!(
                        main["at"] == old["at"] && main["duration"] == old["duration"],
                        "{id}: edited backing"
                    );
                } else {
                    ensure!(
                        existing.contains_key(format!("{id}.bg").as_str()) == opt.plate,
                        "{id}: repeat the original --plate setting"
                    );
                    ensure!(
                        !existing.contains_key(format!("{id}.accent").as_str())
                            || opt.active_color.is_some(),
                        "{id}: repeat --active-color when updating"
                    );
                    let original = &doc["media"][src];
                    if original.get("align").is_none() {
                        let size = serde_json::from_value(original["size"].clone())?;
                        ensure!(
                            old["rect"] == json!(caption_box(canvas, size, &[])?),
                            "{id}: edited caption placement"
                        );
                    }
                }
                let mut changed = json!({});
                let mut expected = old.clone();
                for key in allowed {
                    if old[key] != c[key] {
                        changed[key] = c[key].clone();
                        expected[key] = c[key].clone();
                    }
                }
                ensure!(expected == *c, "{id}: caption has custom properties");
                if changed != json!({}) {
                    result.push(json!({"op":"set","id":id,"fields":changed}));
                }
            } else {
                result.push(json!({"op":"add","clip":c}));
            }
        }
        // Check the complete replacement set, including retained captions.
        for c in &self.clips {
            existing.insert(c["id"].as_str().unwrap(), c);
        }
        let mut occupied = existing
            .into_iter()
            .map(|(id, c)| {
                let a = c["at"].as_u64().unwrap();
                (
                    c["track"].as_u64().unwrap(),
                    a,
                    a + c["duration"].as_u64().unwrap(),
                    id,
                )
            })
            .collect::<Vec<_>>();
        occupied.sort_unstable();
        for w in occupied.windows(2) {
            let (track, _, end, id) = w[0];
            let (next, start, _, other) = w[1];
            ensure!(
                track != next || end <= start,
                "{other} overlaps {id} on track {track} at frame {start}"
            );
        }
        Ok(result)
    }
}

impl Options {
    pub(super) fn run(self) -> Result<()> {
        identifier(&self.prefix)?;
        ensure!(
            self.prefix.len() <= 48,
            "expected a prefix up to 48 characters"
        );
        ensure!(
            !self.plate || self.track > 0,
            "reserve track - 1 for --plate"
        );
        let doc: Value = serde_json::from_reader(fs::File::open(&self.file)?)?;
        ensure!(doc["version"] == 1, "expected Bloodshot v1");
        let prepared = prepare(&self.file, &[])?;
        let canvas = prepared.size.context("expected project size")?;
        let rate = rate(&doc["rate"])?;
        let limit = doc["clips"]
            .as_array()
            .context("expected clips")?
            .iter()
            .map(|c| c["at"].as_u64().unwrap() + c["duration"].as_u64().unwrap())
            .max()
            .context("empty project")?;
        let clock = Clock::new(rate, limit.try_into()?);
        let rect = caption_box(canvas, self.size, &self.rect)?;
        let mut text = String::new();
        fs::File::open(&self.input)?
            .take(4_000_001)
            .read_to_string(&mut text)?;
        ensure!(
            text.len() <= 4_000_000,
            "caption input exceeds 4,000,000 bytes"
        );
        let text = text
            .trim_start_matches('\u{feff}')
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        let text = text.trim();
        ensure!(!text.is_empty(), "empty caption input");
        let transcript = text.starts_with(['[', '{']);
        let mut items = if transcript { words(text)? } else { srt(text)? };
        let truncation = clock.normalize(&mut items, self.clip_to_cut, transcript)?;
        let count = if transcript {
            items.len()
        } else {
            items
                .iter()
                .map(|c| c.text.split_whitespace().count())
                .sum()
        };
        let cues = if transcript {
            clock.phrases(&items)
        } else {
            items
        };
        ensure!(
            (1..=2000).contains(&cues.len()),
            "expected 1..2000 caption cues"
        );
        let color = self.active_color.as_ref().map(|v| v.to_ascii_uppercase());
        if let Some(rgb) = &color {
            ensure!(transcript, "--active-color requires timed words");
            ensure!(self.track < u16::MAX, "reserve track + 1 for highlights");
            ensure!(
                rgb.len() == 7
                    && rgb.starts_with('#')
                    && rgb[1..].bytes().all(|b| b.is_ascii_hexdigit()),
                "expected #RRGGBB"
            );
        }
        let mut layout = Layout::new(self.size, parent(&self.file))?;
        // Like the reference planner, measure alternate two-line layouts
        // in the first batch for small scripts. For longer inputs, shape
        // only the candidates needed to repair an overflowing line.
        if count <= 512 {
            for cue in &cues {
                if !cue.text.contains('\n') && cue.text.len() <= 2048 {
                    for (i, _) in cue.text.match_indices(' ') {
                        let left = cue.text[..i].trim_end();
                        let right = cue.text[i + 1..].trim_start();
                        if !left.is_empty() && !right.is_empty() {
                            layout.measure(&format!("{left}\n{right}"))?;
                        }
                    }
                }
            }
        }
        let mut highlight_runs = 0;
        let mut plan = Plan {
            media: vec![],
            clips: vec![],
        };
        let mut accents = Plan {
            media: vec![],
            clips: vec![],
        };
        let plate = format!("{}.plate", self.prefix);
        if self.plate {
            plan.media.push((
                plate.clone(),
                json!({"type":"solid","color":"#08090BE0","radius":14}),
            ));
        }
        let (mut gaps, mut active, mut last, mut two_lines, mut highlighted) = (0, 0, 0, 0, 0);
        let custom = !self.rect.is_empty();
        for (i, cue) in cues.iter().enumerate() {
            let id = format!("{}.{}", self.prefix, cue.key);
            let src = format!("{id}.text");
            let (a, b) = (clock.sample(cue.start), clock.sample(cue.end));
            ensure!(a < b, "{id}: no frame samples this cue");
            ensure!(
                b <= clock.limit,
                "{id}: frame {b} exceeds the project end {limit}"
            );
            if i > 0 && a > last {
                gaps += 1;
            }
            active += b - a;
            last = b;
            let label = layout
                .fit(&cue.text, rect)
                .with_context(|| format!("laying out {id}"))?;
            if label.contains('\n') {
                two_lines += 1;
            }
            let mut spec = source(&label, self.size, custom);
            let clip = json!({"id":id,"src":src,"track":self.track,"at":a,"in":0,"duration":b-a,"rect":rect});
            if self.plate {
                let box_rect = layout.backing(&label, self.size, rect, custom, canvas)?;
                plan.clips.push(
                    json!({"id":format!("{id}.bg"),"src":plate,"track":self.track-1,
                    "at":a,"in":0,"duration":b-a,"rect":box_rect}),
                );
            }
            plan.media.push((src, spec.clone()));
            if let Some(rgb) = &color {
                let before = layout.cache.len();
                let (accent, n) = layout.accent(cue, &label, rect, &clock, clip.clone())?;
                highlight_runs += layout.cache.len() - before;
                highlighted += n;
                spec["color"] = json!(rgb);
                accents.media.push((format!("{id}.accent.text"), spec));
                accents.clips.push(accent);
            }
            plan.clips.push(clip);
        }
        plan.media.extend(accents.media);
        plan.clips.extend(accents.clips);
        let edits = plan.operations(&doc, &self, canvas)?;
        if let Some(output) = self.output {
            return ops::commit(self.file, edits, output);
        }
        if self.emit_ops {
            println!("{}", Value::Array(edits));
            return Ok(());
        }
        let start = clock.sample(cues[0].start);
        let measurements = layout.cache.len();
        let batches = (measurements - highlight_runs).div_ceil(512) + highlight_runs.div_ceil(512);
        let mut report = json!({"ok":true,"revision":edits[0]["revision"],
            "format":if transcript{"words"}else{"srt"},"rate":rate.to_string(),"prefix":self.prefix,
            "cues":cues.len(),"words":count,"start":start,"end":last,"active_frames":active,
            "gaps":gaps,"gap_frames":last-start-active,"track":self.track,"rect":rect,
            "size":self.size,"plate":self.plate,"two_lines":two_lines,
            "measurements":measurements,"batches":batches,"ops":edits});
        if let Some(truncation) = truncation {
            report["truncation"] = truncation;
        }
        if let Some(rgb) = color {
            report["active_color"] = json!(rgb);
            report["active_track"] = json!(self.track + 1);
            report["highlighted_words"] = json!(highlighted);
            report["unsampled_words"] = json!(count - highlighted);
        }
        println!("{report}");
        Ok(())
    }
}

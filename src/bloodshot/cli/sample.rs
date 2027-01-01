//! Resolve the source picture, event and screen-space position of each sample.
mod clock;
mod projection;

use super::{Input, Position, ops, parent};
use anyhow::{Context, Result, ensure};
use clock::Source;
use ironshot::events::{self, Row};
use serde_json::{Value, json};
use std::{ops::Range, path::Path};

#[derive(Debug, Clone, clap::Args)]
pub(crate) struct Options {
    #[command(flatten)]
    input: Input,
    /// Visual clip ID on the main timeline.
    #[arg(long)]
    clip: String,
    /// Project a layer inside the named composition clip.
    #[arg(long)]
    inside: Option<String>,
    /// Inclusive start frame, time or @marker.
    #[arg(long)]
    from: Option<Position>,
    /// Exclusive end frame, time or @marker.
    #[arg(long)]
    to: Option<Position>,
    /// Sample every Nth frame.
    #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u32).range(1..=100000))]
    step: u32,
    /// Only print rows showing this zero-based source picture.
    #[arg(long)]
    picture: Option<u32>,
    /// Normalized source point, defaulting to the center.
    #[arg(long,num_args=2,value_names=["U","V"])]
    uv: Option<Vec<f64>>,
    /// Include events attached to the selected media.
    #[arg(long)]
    events: bool,
    /// Select a single event ID.
    #[arg(long)]
    event_id: Option<String>,
    /// Select events of this kind.
    #[arg(long)]
    event_kind: Option<String>,
    /// Accepted for compatibility. Sample output is always JSON.
    #[arg(long)]
    json: bool,
}

struct Layer<'a> {
    doc: &'a Value,
    clip: &'a Value,
    canvas: [u32; 2],
    span: Range<u32>,
    source: Source,
}
fn number(value: &Value) -> Result<u32> {
    Ok(value
        .as_u64()
        .context("expected a nonnegative integer frame")?
        .try_into()?)
}
impl<'a> Layer<'a> {
    fn read(doc: &'a Value, path: &Path, id: &str) -> Result<Self> {
        let clip = doc["clips"]
            .as_array()
            .context("expected a Bloodshot v1 project")?
            .iter()
            .find(|c| c["id"] == id)
            .with_context(|| format!("unknown clip: {id}"))?;
        let first = number(&clip["at"])?;
        let end = first
            .checked_add(number(&clip["duration"])?)
            .context("clip extends beyond frame range")?;
        let media = clip["src"].as_str().context("invalid source id")?;
        ensure!(
            clip["video"] != false && doc["media"][media]["type"] != "adjustment",
            "{id} must be a visual layer"
        );
        Ok(Self {
            doc,
            clip,
            canvas: serde_json::from_value(doc["size"].clone())?,
            span: first..end,
            source: Source::new(doc, parent(path), clip)?,
        })
    }
    fn pinned(&self) -> bool {
        self.clip.get("pin").is_some()
    }
    fn project(&self, frame: u32) -> Result<projection::Projection> {
        projection::project(self.doc, self.clip, self.canvas, self.source.size, frame)
    }
}

struct Sampler<'a> {
    outer: Layer<'a>,
    inner: Option<Layer<'a>>,
    uv: [f64; 2],
}
impl Sampler<'_> {
    fn target(&self) -> &Layer<'_> {
        self.inner.as_ref().unwrap_or(&self.outer)
    }
    fn columns(&self) -> Vec<&'static str> {
        let mut cols = vec!["frame"];
        if self.outer.source.composition.is_some() {
            cols.push("comp_frame");
        }
        if self.target().source.count.is_some() {
            cols.extend(["picture", "pts_ns"]);
        }
        if self.target().pinned() {
            cols.extend(["track_frame", "confidence"]);
        }
        cols.extend(["x", "y", "status"]);
        if !self.outer.pinned() {
            cols.push("margin_px");
        }
        cols
    }

    fn tick(&self, frame: u32) -> Result<Row> {
        let target = self.target();
        let comp_frame = if self.outer.source.composition.is_some() {
            Some(self.outer.source.comp_frame(i64::from(frame))?.try_into()?)
        } else {
            None
        };
        let t = if self.inner.is_some() {
            comp_frame.context("expected a composition")?
        } else {
            frame
        };
        let picture = if target.source.count.is_some() && target.span.contains(&t) {
            Some(target.source.picture(i64::from(t))?)
        } else {
            None
        };
        let speed_sign = self.outer.source.speed_sign
            * self
                .inner
                .as_ref()
                .map_or(1, |layer| layer.source.speed_sign);
        Ok(Row {
            frame,
            comp_frame,
            picture: picture.map(|p| p.0),
            pts_ns: picture.map(|p| p.1.try_into()).transpose()?,
            speed_sign: speed_sign.try_into()?,
        })
    }

    fn row(&self, tick: &Row, uncovered: &mut Vec<u32>) -> Result<Value> {
        let layer = self.target();
        let mut values = vec![json!(tick.frame)];
        if let Some(child) = tick.comp_frame {
            values.push(json!(child));
        }
        if layer.source.count.is_some() {
            values.extend([json!(tick.picture), json!(tick.pts_ns)]);
        }
        let t = if self.inner.is_some() {
            tick.comp_frame.context("missing composition tick")?
        } else {
            tick.frame
        };
        let outer = (!self.outer.pinned())
            .then(|| self.outer.project(tick.frame))
            .transpose()?;
        let [u, v] = self.uv;
        let (point, status) = if !layer.span.contains(&t) {
            if layer.pinned() {
                values.extend([Value::Null, Value::Null]);
            }
            (None, "inactive".to_owned())
        } else if layer.pinned() {
            let pin = layer
                .source
                .pin(i64::from(t), self.uv)?
                .context("missing pin sample")?;
            values.extend([json!(pin.clock), pin.confidence]);
            let mut status = pin.status;
            let point = if let Some(point) = pin.point {
                let [x, y] = projection::transform(layer.doc, layer.clip, i64::from(t), point)?;
                if let Some(outer) = &outer {
                    let (x, y, visible) = outer.uv(
                        x / f64::from(layer.canvas[0]),
                        y / f64::from(layer.canvas[1]),
                    );
                    if !visible {
                        status = "cropped".into();
                    }
                    Some([x, y])
                } else {
                    Some([x, y])
                }
            } else {
                None
            };
            (point, status)
        } else {
            let outer = outer.as_ref().context("missing outer projection")?;
            let (x, y, visible) = if self.inner.is_some() {
                outer.inside(&layer.project(t)?, u, v)
            } else {
                outer.uv(u, v)
            };
            (Some([x, y]), if visible { "ok" } else { "cropped" }.into())
        };
        values.push(json!(point.map(|p| p[0])));
        values.push(json!(point.map(|p| p[1])));
        values.push(Value::String(status));
        if let Some(outer) = outer {
            let margin = outer.margin();
            if margin.is_none_or(|m| m < -1e-5) {
                uncovered.push(tick.frame);
            }
            values.push(json!(margin));
        }
        Ok(Value::Array(values))
    }
}

impl Options {
    pub(super) fn run(self) -> Result<()> {
        let path = &self.input.file;
        let doc = crate::batch::project(path, &self.input.overrides)?;
        ensure!(
            doc["version"] == 1,
            "sample requires a Bloodshot v1 project"
        );
        let rate = crate::bloodshot::rate(&doc["rate"])?;
        let uv = self.uv.map_or([0.5, 0.5], |v| [v[0], v[1]]);
        ensure!(
            uv.iter().all(|x| (0.0..=1.0).contains(x)),
            "expected normalized UV coordinates in 0..1"
        );
        let mut render_doc = doc.clone();
        // Tracking data is evaluated by the sampler on source pictures.
        // Validate the underlying edit separately from these bindings.
        if let Some(clips) = render_doc["clips"].as_array_mut() {
            for clip in clips.iter_mut().filter_map(Value::as_object_mut) {
                clip.remove("pin");
            }
        }
        let prepared = crate::bloodshot::prepare_value(render_doc, path, false)?;
        let outer = Layer::read(&doc, path, &self.clip)?;
        let resolve = |p: &Position| p.resolve(rate, &prepared.markers);
        let lo = self
            .from
            .as_ref()
            .map(resolve)
            .transpose()?
            .unwrap_or(outer.span.start);
        let hi = self
            .to
            .as_ref()
            .map(resolve)
            .transpose()?
            .unwrap_or(outer.span.end);
        ensure!(
            outer.span.contains(&lo) && lo < hi && hi <= outer.span.end,
            "sample range outside the selected clip"
        );
        ensure!(
            (hi - lo).div_ceil(self.step) <= 16_384,
            "select at most 16384 frames; shorten the range or increase --step"
        );
        let child;
        let inner = if let Some(id) = &self.inside {
            ensure!(!outer.pinned(), "choose an unpinned composition clip");
            let path = outer
                .source
                .composition
                .as_ref()
                .context("--inside requires a composition")?;
            child = crate::batch::project(path, &[])?;
            Some(Layer::read(&child, path, id)?)
        } else {
            None
        };
        let sampler = Sampler { outer, inner, uv };
        let source = &sampler.target().source;
        let events = self.events || self.event_id.is_some() || self.event_kind.is_some();
        ensure!(
            !events || source.count.is_some(),
            "events require a movie or frame sequence"
        );
        if let Some(picture) = self.picture {
            ensure!(
                source.count.is_some_and(|n| picture < n),
                "invalid zero-based source picture"
            );
        }

        let mut ticks = Vec::new();
        let mut rows = Vec::new();
        let mut uncovered = Vec::new();
        for frame in (lo..hi).step_by(self.step as usize) {
            let tick = sampler.tick(frame)?;
            if self.picture.is_none() || self.picture == tick.picture {
                rows.push(sampler.row(&tick, &mut uncovered)?);
            }
            if events {
                ticks.push(tick);
            }
        }
        let mut out = json!({"ok":true,"revision":ops::revision(&doc),"clip":self.clip,"range":[lo,hi],"step":self.step,"columns":sampler.columns()});
        if let Some(inside) = self.inside {
            out["inside"] = Value::String(inside);
        }
        if !sampler.outer.pinned() && !rows.is_empty() {
            out["uncovered"] = json!(uncovered);
        }
        out["rows"] = Value::Array(rows);
        if events {
            let (hits, trimmed) = events::resolve(
                &Value::Array(source.events.clone()),
                &ticks,
                rate,
                source.frame_origin,
                self.event_id.as_deref(),
                self.event_kind.as_deref(),
            )?;
            out["events"] = hits;
            out["trimmed_out"] = trimmed;
        }
        println!("{out}");
        Ok(())
    }
}

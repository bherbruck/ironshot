//! Source-picture events for Bloodshot timelines.
//!
//! [`validate`] checks one media item's event array. [`resolve`] joins those
//! events to a window of sampled pictures, including repeated holds, reverse
//! playback and nested compositions. Times use the project clock.

mod check;
#[cfg(test)]
mod tests;

use crate::animation::FrameRate;
use serde_json::{Value, json};
use thiserror::Error;

const PPM: i64 = 1_000_000;

/// One sampled observation. A missing picture produces no hit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Row {
    /// Zero-based project frame.
    pub frame: u32,
    /// Zero-based source picture before the frame origin is applied.
    pub picture: Option<u32>,
    /// Frame in a nested composition, when present.
    pub comp_frame: Option<u32>,
    /// Playback direction, either -1 (reverse), 0 (hold), or 1 (forward).
    pub speed_sign: i32,
    /// Source presentation timestamp. It describes the picture, whereas
    /// encounter samples are positioned on the project frame clock.
    pub pts_ns: Option<i64>,
}

/// The input path and reason for an invalid event or sample.
#[derive(Debug, Error)]
#[error("{field}: {message}")]
pub struct EventError {
    pub field: String,
    pub message: String,
}

fn invalid(field: impl Into<String>, message: impl Into<String>) -> EventError {
    EventError {
        field: field.into(),
        message: message.into(),
    }
}

struct Event<'a> {
    source: &'a Value,
    id: &'a str,
    kind: &'a str,
    picture: i64,
    sub: i64,
    offset: i64,
}

struct Picture<'a> {
    events: &'a [Event<'a>],
    occurrence: usize,
    total: usize,
}

/// Validate the events of a single media item. When the source length is
/// known, `count` is the exclusive upper bound on zero-based picture indices.
pub fn validate(events: &Value, count: Option<u32>) -> Result<(), EventError> {
    check::parse(events, count).map(drop)
}

// Positive rational products can exceed i64 at high frame counts. Both the
// 48 kHz boundary and the sub-frame displacement fit i64 after division.
fn nearest_even(n: i128, d: i128) -> i64 {
    let q = n / d;
    let twice = 2 * (n % d);
    (q + i128::from(twice > d || (twice == d && q % 2 == 1))) as i64
}

fn boundary(rate: FrameRate, frame: i128) -> i64 {
    nearest_even(
        frame * 48_000 * i128::from(rate.denominator()),
        i128::from(rate.numerator()),
    )
}

impl Event<'_> {
    fn displacement(&self, direction: i32, span: i64) -> i64 {
        if self.offset != 0 {
            return self.offset;
        }
        let ppm = if direction < 0 && self.sub != 0 {
            PPM - 1 - self.sub
        } else {
            self.sub
        };
        nearest_even(i128::from(ppm * span), i128::from(PPM))
    }

    fn hit(
        &self,
        row: &Row,
        origin: i64,
        occurrence: usize,
        total: usize,
        sample: i64,
    ) -> Result<Value, EventError> {
        let source_frame = origin
            .checked_add(self.picture)
            .ok_or_else(|| invalid("frame_origin", "source frame overflow"))?;
        let mut hit = json!({
            "id": self.id,
            "kind": self.kind,
            "picture": self.picture,
            "source_frame": source_frame,
            "frame": row.frame,
            "occurrence": occurrence,
            "occurrences": total,
            "sub_frame_ppm": self.sub,
            "sample_offset": self.offset,
            "sample_48k": sample,
        });
        if let Some(frame) = row.comp_frame {
            hit["comp_frame"] = frame.into();
        }
        hit["tags"] = self
            .source
            .get("tags")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        for name in ["world_pos_mm", "uv_ppm", "intensity_ppm"] {
            if let Some(value) = self.source.get(name) {
                hit[name] = value.clone();
            }
        }
        Ok(hit)
    }
}

/// Return `(hits, trimmed_out)` for the provided sample window. Optional ID
/// and kind filters are conjunctive. Each displayed source picture contributes
/// one hit per matching event. Trimmed IDs are ordered by source time.
///
/// Hits are sorted by project frame, absolute 48 kHz sample, then ID. A
/// nonzero signed sample offset overrides the fractional picture position.
/// The frame origin affects source frame labels only. Metadata stays on the
/// source event. A caller sampling a long hold can resolve a smaller window
/// to bound the number of output objects.
pub fn resolve(
    events: &Value,
    rows: &[Row],
    rate: FrameRate,
    origin: i64,
    id: Option<&str>,
    kind: Option<&str>,
) -> Result<(Value, Value), EventError> {
    let mut events = check::parse(events, None)?;
    events.retain(|e| id.is_none_or(|s| e.id == s) && kind.is_none_or(|s| e.kind == s));
    events.sort_unstable_by_key(|e| (e.picture, e.sub, e.offset, e.id));

    // Only index pictures with matching events. Retain all their occurrences
    // so a long hold has the correct total even when seeking out of order.
    let mut pictures: Vec<_> = events
        .chunk_by(|a, b| a.picture == b.picture)
        .map(|events| Picture {
            events,
            occurrence: 0,
            total: 0,
        })
        .collect();
    let mut visible = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if !(-1..=1).contains(&row.speed_sign) {
            return Err(invalid(
                format!("samples[{i}].speed_sign"),
                "expected -1, 0 or 1",
            ));
        }
        if let Some(picture) = row.picture
            && let Ok(group) =
                pictures.binary_search_by_key(&i64::from(picture), |g| g.events[0].picture)
        {
            pictures[group].total += 1;
            visible.push((row, group));
        }
    }
    let trimmed = pictures
        .iter()
        .filter(|g| g.total == 0)
        .flat_map(|g| g.events)
        .map(|e| Value::from(e.id))
        .collect();
    visible.sort_by_key(|(row, _)| row.frame);
    let mut hits = Vec::new();
    let mut frame_hits = Vec::new();
    for frame in visible.chunk_by(|(a, _), (b, _)| a.frame == b.frame) {
        let index = i128::from(frame[0].0.frame);
        let start = boundary(rate, index);
        let span = boundary(rate, index + 1) - start;
        for &(row, group) in frame {
            let picture = &mut pictures[group];
            for event in picture.events {
                let sample = start + event.displacement(row.speed_sign, span);
                let hit = event.hit(row, origin, picture.occurrence, picture.total, sample)?;
                frame_hits.push((sample, event.id, hit));
            }
            picture.occurrence += 1;
        }
        frame_hits.sort_by_key(|&(sample, id, _)| (sample, id));
        hits.extend(frame_hits.drain(..).map(|(_, _, hit)| hit));
    }
    Ok((Value::Array(hits), Value::Array(trimmed)))
}

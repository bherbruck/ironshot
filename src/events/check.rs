use super::{Event, EventError, PPM, Value, invalid};
use std::collections::HashSet;

const MAX_PICTURE: i64 = (1 << 53) - 1;
const WORLD_MM: i64 = 1_000_000_000_000;

fn printable(c: char) -> bool {
    c == ' '
        || !(c.is_control()
            || c.is_whitespace()
            || matches!(c,
        '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{feff}'))
}

fn short_text(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.chars().nth(64).is_none())
}

fn tags(value: &Value, i: usize) -> Result<(), EventError> {
    let tags = value.as_array().filter(|a| a.len() <= 32).ok_or_else(|| {
        invalid(
            format!("events[{i}].tags"),
            "expected an array of at most 32 tags",
        )
    })?;
    let mut unique = HashSet::with_capacity(tags.len());
    for (j, item) in tags.iter().enumerate() {
        let path = || format!("events[{i}].tags[{j}]");
        let tag = short_text(item).ok_or_else(|| invalid(path(), "expected 1..64 characters"))?;
        if !unique.insert(tag) {
            return Err(invalid(path(), "duplicate event tag"));
        }
    }
    Ok(())
}

fn metadata(value: &Value, i: usize) -> Result<(), EventError> {
    let meta = value.as_object().filter(|m| m.len() <= 16).ok_or_else(|| {
        invalid(
            format!("events[{i}].meta"),
            "expected a flat object of at most 16 entries",
        )
    })?;
    for (key, value) in meta {
        if key.is_empty() || !(value.is_string() || value.is_i64() || value.is_boolean()) {
            return Err(invalid(
                format!("events[{i}].meta.{key}"),
                "expected a nonempty key and a string, integer or boolean",
            ));
        }
    }
    Ok(())
}

fn event(source: &Value, i: usize, count: Option<u32>) -> Result<Event<'_>, EventError> {
    let field = |name: &str| format!("events[{i}].{name}");
    let object = source
        .as_object()
        .ok_or_else(|| invalid(format!("events[{i}]"), "expected an event object"))?;
    for name in object.keys() {
        if !matches!(
            name.as_str(),
            "id" | "kind"
                | "picture"
                | "sub_frame_ppm"
                | "sample_offset"
                | "tags"
                | "world_pos_mm"
                | "uv_ppm"
                | "intensity_ppm"
                | "meta"
        ) {
            return Err(invalid(field(name), "unknown event field"));
        }
    }
    let id = source["id"]
        .as_str()
        .filter(|s| {
            (1..=128).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
        .ok_or_else(|| {
            invalid(
                field("id"),
                "expected 1..128 ASCII letters, digits, dots, dashes or underscores",
            )
        })?;
    let kind = short_text(&source["kind"])
        .filter(|s| s.chars().all(printable))
        .ok_or_else(|| invalid(field("kind"), "expected 1..64 printable characters"))?;
    let integer = |name: &str, min: i64, max: i64| {
        object
            .get(name)
            .map(|v| {
                v.as_i64()
                    .filter(|n| (min..=max).contains(n))
                    .ok_or_else(|| {
                        invalid(field(name), format!("expected an integer in {min}..={max}"))
                    })
            })
            .transpose()
    };
    let picture = integer("picture", 0, MAX_PICTURE)?
        .ok_or_else(|| invalid(field("picture"), "missing source picture"))?;
    if count.is_some_and(|n| picture >= i64::from(n)) {
        return Err(invalid(field("picture"), "picture is outside the source"));
    }
    let sub = integer("sub_frame_ppm", 0, PPM - 1)?.unwrap_or(0);
    let offset = integer("sample_offset", -480_000, 480_000)?.unwrap_or(0);
    integer("intensity_ppm", 0, PPM)?;
    for (name, len, min, max) in [
        ("world_pos_mm", 3, -WORLD_MM, WORLD_MM),
        ("uv_ppm", 2, 0, PPM),
    ] {
        if let Some(v) = object.get(name) {
            let components = v
                .as_array()
                .filter(|a| a.len() == len)
                .ok_or_else(|| invalid(field(name), format!("expected {len} components")))?;
            for (j, x) in components.iter().enumerate() {
                if !x.as_i64().is_some_and(|n| (min..=max).contains(&n)) {
                    return Err(invalid(
                        format!("events[{i}].{name}[{j}]"),
                        format!("expected an integer in {min}..={max}"),
                    ));
                }
            }
        }
    }
    if let Some(v) = object.get("tags") {
        tags(v, i)?;
    }
    if let Some(v) = object.get("meta") {
        metadata(v, i)?;
    }
    Ok(Event {
        source,
        id,
        kind,
        picture,
        sub,
        offset,
    })
}

pub(super) fn parse(events: &Value, count: Option<u32>) -> Result<Vec<Event<'_>>, EventError> {
    let items = events
        .as_array()
        .filter(|a| a.len() <= 10_000)
        .ok_or_else(|| invalid("events", "expected an array of at most 10000 events"))?;
    let mut ids = HashSet::with_capacity(items.len());
    let mut parsed = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let item = event(item, i, count)?;
        if !ids.insert(item.id) {
            return Err(invalid(
                format!("events[{i}].id"),
                format!("duplicate event ID '{}'", item.id),
            ));
        }
        parsed.push(item);
    }
    Ok(parsed)
}

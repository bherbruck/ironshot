//! SVG presentation attributes and inherited inline styles. Reject features
//! requiring compositing or paint servers before emitting any operations.
use super::{Node, Point, Transform, length};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;
use svgtypes::{Color, TransformListParser, TransformListToken as Token};

pub(super) struct Paint {
    pub fill: Option<String>,
    pub stroke: Option<String>,
    pub width: f64,
    pub round_cap: bool,
    pub round_join: bool,
}

#[derive(Clone, Default)]
pub(super) struct Style(BTreeMap<String, String>);

fn property(key: &str) -> bool {
    matches!(
        key,
        "fill"
            | "fill-opacity"
            | "fill-rule"
            | "color"
            | "stroke"
            | "stroke-opacity"
            | "stroke-width"
            | "stroke-linejoin"
            | "stroke-linecap"
            | "opacity"
    )
}

fn attribute(tag: &str, key: &str) -> bool {
    if matches!(
        key,
        "id" | "transform" | "style" | "class" | "role" | "focusable" | "aria-hidden"
    ) || key.starts_with("data-")
    {
        return true;
    }
    match tag {
        "svg" => matches!(
            key,
            "viewBox" | "width" | "height" | "preserveAspectRatio" | "version"
        ),
        "circle" => matches!(key, "cx" | "cy" | "r"),
        "rect" => matches!(key, "x" | "y" | "width" | "height" | "rx" | "ry"),
        "path" => key == "d",
        _ => false,
    }
}

fn opacity(raw: &str) -> Result<f64> {
    let n = raw.parse()?;
    ensure!((0.0..=1.0).contains(&n), "SVG opacity must be in 0..1");
    Ok(n)
}

fn color(value: &str) -> Result<Color> {
    let raw = value.to_ascii_lowercase();
    if let Some(body) = raw.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let channels = body
            .split(',')
            .map(|v| v.trim().parse::<u8>())
            .collect::<Result<Vec<_>, _>>()?;
        let [r, g, b] = channels[..] else {
            bail!("expected three RGB channels")
        };
        return Ok(Color::new_rgb(r, g, b));
    }
    ensure!(
        raw.starts_with('#') || raw.bytes().all(|b| b.is_ascii_alphabetic()),
        "unsupported SVG color {value}"
    );
    Ok(raw.parse()?)
}

fn ink(value: &str, current: Color, alpha: f64) -> Result<Option<String>> {
    let c = match value {
        "none" => return Ok(None),
        "currentColor" => current,
        _ => color(value)?,
    };
    let a = (f64::from(c.alpha) * alpha).round_ties_even() as u8;
    if a == 0 {
        return Ok(None);
    }
    let mut text = format!("#{:02x}{:02x}{:02x}", c.red, c.green, c.blue);
    if a < 255 {
        text.push_str(&format!("{a:02x}"));
    }
    Ok(Some(text))
}

impl Style {
    pub fn child(&self, node: Node<'_, '_>) -> Result<(Self, Paint, f64)> {
        let mut next = self.clone();
        let tag = node.tag_name().name();
        for attr in node.attributes() {
            let key = attr.name();
            ensure!(attr.namespace().is_none(), "namespaced SVG attribute {key}");
            if property(key) {
                next.0.insert(key.into(), attr.value().trim().into());
            } else {
                ensure!(attribute(tag, key), "unsupported attribute {key} on {tag}");
            }
        }
        // Inline declarations come after presentation attributes in the cascade.
        if let Some(css) = node.attribute("style") {
            ensure!(
                css.len() <= 4096 && !css.contains('!'),
                "unsupported or overlong SVG style"
            );
            for item in css.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let (key, value) = item.split_once(':').context("invalid SVG style")?;
                let key = key.trim().to_ascii_lowercase();
                ensure!(
                    property(&key) && !value.trim().is_empty(),
                    "unsupported SVG style property {key}"
                );
                next.0.insert(key, value.trim().into());
            }
        }
        let local = opacity(next.0.remove("opacity").as_deref().unwrap_or("1"))?;
        let get =
            |key: &str, default: &'static str| next.0.get(key).map_or(default, String::as_str);
        ensure!(
            get("fill-rule", "nonzero") == "nonzero",
            "only nonzero winding is supported"
        );
        let cap = get("stroke-linecap", "butt");
        let join = get("stroke-linejoin", "miter");
        ensure!(
            matches!(cap, "butt" | "square" | "round")
                && matches!(join, "round" | "miter" | "bevel"),
            "invalid SVG stroke style"
        );
        let width = length(get("stroke-width", "1"))?;
        ensure!(width > 0., "stroke width must be positive");
        let current = color(get("color", "black"))?;
        let fill = ink(
            get("fill", "black"),
            current,
            opacity(get("fill-opacity", "1"))?,
        )?;
        let stroke = ink(
            get("stroke", "none"),
            current,
            opacity(get("stroke-opacity", "1"))?,
        )?;
        let paint = Paint {
            width: if stroke.is_some() { width } else { 0. },
            fill,
            stroke,
            round_cap: cap == "round",
            round_join: join == "round",
        };
        Ok((next, paint, local))
    }
}

pub(super) fn transform(text: &str) -> Result<Transform> {
    ensure!(
        text.len() <= 1024 && (1..=16).contains(&text.matches('(').count()),
        "invalid SVG transform list"
    );
    let mut xf = Transform::IDENTITY;
    for token in TransformListParser::from(text) {
        xf *= match token? {
            Token::Translate { tx, ty } if tx.abs().max(ty.abs()) <= 65536. => {
                Transform::from_translation(Point::new(tx, ty))
            }
            Token::Scale { sx, sy } if sx == sy && sx > 0. && sx <= 65536. => {
                Transform::from_scale(Point::splat(sx))
            }
            Token::Rotate { angle } if angle.abs() <= 65536. => {
                Transform::from_angle(angle.to_radians())
            }
            _ => bail!("use translate, rotate, or uniform positive scale"),
        };
    }
    ensure!(
        xf.is_finite() && (1. / 128.0..=128.0).contains(&xf.matrix2.x_axis.length()),
        "invalid SVG transform"
    );
    Ok(xf)
}

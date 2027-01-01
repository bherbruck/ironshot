//! Bloodshot v1 labels. Shape once, then animate whole source clusters.
mod animator;
mod layout;
mod rail;

use super::{Pixels, transform::Curve};
use animator::Animator;
use anyhow::{Context, Result, ensure};
use ironshot::{
    glam::{Affine2, Vec4, vec2},
    shading::srgb,
};
use layout::{FontSource, Fonts, Line};
use serde::Deserialize;
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use tiny_skia::{FillRule, Paint, Pixmap, Transform};

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Align {
    Left,
    #[default]
    Center,
    Right,
}
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Vertical {
    Top,
    #[default]
    Center,
    Bottom,
}
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Weight {
    Light,
    #[default]
    Regular,
    Medium,
    Semibold,
    Bold,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: String,
    color: Option<String>,
    alpha: Option<f32>,
    size: Option<f32>,
    line_height: Option<f32>,
    font: Option<String>,
    font_sha256: Option<String>,
    weight: Option<Weight>,
    #[serde(default)]
    align: Align,
    #[serde(default)]
    valign: Vertical,
    tracking_em: Option<Curve>,
    antialias: Option<bool>,
    text_path: Option<Value>,
    path_offset: Option<Curve>,
    path_progress: Option<Curve>,
    animator: Option<Animator>,
}

pub(crate) struct TextPlate {
    lines: Vec<Line>,
    fonts: Fonts,
    size: f32,
    leading: f32,
    color: Vec4,
    align: Align,
    valign: Vertical,
    tracking: Option<Curve>,
    antialias: bool,
    guide: Option<rail::Guide>,
    animator: Option<Animator>,
    animated: bool,
}

fn paint(hex: &str, alpha: f32) -> Result<Vec4> {
    ensure!((0.0..=1.0).contains(&alpha), "text alpha must be in 0..=1");
    let hex = hex
        .strip_prefix('#')
        .context("expected #RRGGBB or #RRGGBBAA")?;
    ensure!(
        matches!(hex.len(), 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid text color"
    );
    let mut bytes = [255u8; 4];
    for (index, channel) in bytes.iter_mut().take(hex.len() / 2).enumerate() {
        *channel = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)?;
    }
    let [r, g, b, a] = bytes;
    Ok(srgb([r, g, b]).extend(1.) * (alpha * f32::from(a) / 255.))
}

impl TextPlate {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn new(spec: Value, base: &Path) -> Result<Self> {
        Self::prepare(spec, FontSource::Files(base))
    }

    /// Shape the supplied face without filesystem access. For symbolic font
    /// names the caller provides the bytes for the requested family and weight.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn from_bytes(spec: Value, bytes: &[u8]) -> Result<Self> {
        Self::prepare(spec, FontSource::Memory(bytes))
    }

    fn prepare(spec: Value, source: FontSource<'_>) -> Result<Self> {
        for object in [
            Some(&spec),
            spec.get("animator"),
            spec.get("animator").and_then(|a| a.get("selector")),
        ]
        .into_iter()
        .flatten()
        {
            let fields = object
                .as_object()
                .context("expected named text properties")?;
            ensure!(
                fields.values().all(|v| !v.is_null()),
                "omit unused text properties"
            );
        }
        let spec: Spec = serde_json::from_value(spec).context("invalid text generator")?;
        ensure!(
            spec.kind.as_deref().is_none_or(|k| k == "text"),
            "expected text generator"
        );
        ensure!(
            !spec.text.trim().is_empty()
                && spec.text.len() <= 2048
                && spec.text.split('\n').count() <= 16
                && !spec
                    .text
                    .chars()
                    .any(|c| c != '\n' && (c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))),
            "expected nonblank text up to 2048 UTF-8 bytes and 16 lines with LF breaks only"
        );
        let size = spec.size.unwrap_or(64.);
        let leading = spec.line_height.unwrap_or(size * 16. / 13.);
        ensure!(
            (6.0..=1024.).contains(&size),
            "text size must be in 6..=1024"
        );
        ensure!(
            (1.0..=7680.).contains(&leading),
            "line_height must be in 1..=7680"
        );
        let color = paint(
            spec.color.as_deref().unwrap_or("#FFFFFF"),
            spec.alpha.unwrap_or(1.),
        )?;
        if let Some(c) = &spec.tracking_em {
            c.validate(-1.0..=1.).context("tracking_em")?;
        }
        let tracked = !matches!(&spec.tracking_em, None | Some(Curve::Constant(0.)));
        ensure!(
            spec.text_path.is_some()
                || (spec.path_offset.is_none() && spec.path_progress.is_none()),
            "path_offset and path_progress require text_path"
        );
        let glyphs = tracked || spec.animator.is_some() || spec.text_path.is_some();
        ensure!(
            !glyphs || !spec.text.contains('\n'),
            "tracking, glyph animation and text paths require one line"
        );
        let motion = spec
            .animator
            .as_ref()
            .map(Animator::validate)
            .transpose()?
            .unwrap_or(false);
        let fonts = Fonts::load(&spec, source, size, glyphs)?;
        let lines = fonts.shape(&spec.text)?;
        let guide = if let Some(path) = &spec.text_path {
            let gaps = spec
                .tracking_em
                .as_ref()
                .map_or([0.; 2], Curve::bounds)
                .map(|em| em * size);
            Some(rail::Guide::parse(
                path,
                spec.path_offset,
                spec.path_progress,
                &lines[0],
                gaps,
            )?)
        } else {
            None
        };
        let animated = motion
            || matches!(spec.tracking_em, Some(Curve::Keys(_)))
            || guide.as_ref().is_some_and(rail::Guide::animated);
        Ok(Self {
            lines,
            fonts,
            size,
            leading,
            color,
            align: spec.align,
            valign: spec.valign,
            tracking: spec.tracking_em,
            antialias: spec.antialias.unwrap_or(true),
            guide,
            animator: spec.animator,
            animated,
        })
    }

    pub(crate) fn animated(&self) -> bool {
        self.animated
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn line_height(&self) -> f32 {
        self.leading
    }

    /// Advance width and alignment row height of a label in this style.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn measure(&self, text: &str) -> Result<ironshot::glam::Vec2> {
        ensure!(text.len() <= 65536, "label exceeds the measurement limit");
        let lines = self.fonts.shape(text)?;
        let gap = self.gap(0.);
        let width = lines.iter().map(|l| l.span(gap).1).fold(0., f32::max);
        Ok(vec2(
            width,
            self.size * 16. / 13. + (lines.len() - 1) as f32 * self.line_height(),
        ))
    }

    fn gap(&self, frame: f64) -> f32 {
        self.tracking
            .as_ref()
            .map_or(0., |c| c.sample(frame) * self.size)
    }

    pub(super) fn render(&self, [width, height]: [u32; 2], local_frame: f64) -> Result<Pixels> {
        ensure!(
            (1..=8192).contains(&width)
                && (1..=8192).contains(&height)
                && width * height <= 33_554_432,
            "invalid text plate dimensions"
        );
        let align = match self.align {
            Align::Left => 0.,
            Align::Center => 0.5,
            Align::Right => 1.,
        };
        let rail = self
            .guide
            .as_ref()
            .map(|g| g.fit(vec2(width as f32, height as f32), local_frame, align))
            .transpose()?;
        let mut image = Pixmap::new(width, height).context("allocating text coverage")?;
        let row = self.size * 16. / 13.;
        let row = if self.lines.len() == 1 {
            row.min(height as f32)
        } else {
            row
        };
        let free = height as f32 - row - (self.lines.len() - 1) as f32 * self.leading;
        let top = match self.valign {
            Vertical::Top => 0.,
            Vertical::Center => free * 0.5,
            Vertical::Bottom => free,
        };
        let baseline = top + (row + self.fonts.ascent - self.fonts.descent) * 0.5;
        let gap = self.gap(local_frame);
        let animation = self.animator.as_ref().map(|a| a.sample(local_frame));
        // Set coverage at rasterization time. Thresholding a finished bitmap
        // would also discard the animator's fractional glyph opacity.
        let mut brush = Paint {
            anti_alias: self.antialias,
            ..Paint::default()
        };
        for (i, line) in self.lines.iter().enumerate() {
            let (left, advance) = line.span(gap);
            let (length, offset) = rail
                .as_ref()
                .map_or((width as f32, 0.), |r| (r.length, r.offset));
            let x = (length - advance) * align - left + offset;
            let y = baseline + i as f32 * self.leading;
            for (j, cluster) in line.clusters.iter().enumerate() {
                let Some(path) = &cluster.path else {
                    continue;
                };
                let affine = if let Some(a) = &animation {
                    let (transform, opacity) = a.pose(cluster, line);
                    if opacity <= 0. {
                        continue;
                    }
                    brush.set_color_rgba8(255, 255, 255, (opacity * 255.).round() as u8);
                    transform
                } else {
                    brush.set_color_rgba8(255, 255, 255, 255);
                    Affine2::IDENTITY
                };
                let origin = x + cluster.x + j as f32 * gap;
                let placement = match &rail {
                    Some(r) => r.pose(origin, cluster.advance),
                    None => Affine2::from_translation(vec2(origin, y)),
                };
                let [a, b, c, d, tx, ty] = (placement * affine).to_cols_array();
                let matrix = Transform::from_row(a, b, c, d, tx, ty);
                image.fill_path(path, &brush, FillRule::Winding, matrix, None);
            }
        }
        let data = image
            .pixels()
            .iter()
            .map(|p| self.color * (f32::from(p.alpha()) / 255.))
            .collect();
        Ok(Pixels {
            width: width as usize,
            height: height as usize,
            data,
        })
    }
}
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn invalid_text_controls_are_rejected_before_layout() {
        for bad in [
            json!({"text":"over\rinterrupted"}),
            json!({"text":"   "}),
            json!({"text":"a".repeat(2049)}),
            json!({"text":"x\n".repeat(16)}),
            json!({"text":"x","animator":{"tx":null}}),
            json!({"text":"x","animator":{"ty":0,"selector":{"shape":"slope"}}}),
            json!({"text":"x","animator":{"selector":{"amount":1}}}),
            json!({"text":"x","tracking_em":[{"at":0,"value":0.1}],"animator":{"opacity":[]}}),
            json!({"text":"x","animator":{"ty":0,"selector":{"amount":1.2}}}),
            json!({"text":"x","animator":{"ty":0,"selector":{"basis":"lines"}}}),
            json!({"text":"x","font":"mono","weight":"bold"}),
            json!({"text":"x","font_sha256":"0".repeat(64)}),
            json!({"text":"x","font":"bad.ttf","weight":"regular"}),
            json!({"text":"x","tracking_em":-1.1}),
            json!({"text":"x\ny","tracking_em":0.5}),
            json!({"text":"x","color":"#ZZZZZZ"}),
        ] {
            assert!(
                TextPlate::new(bad.clone(), Path::new(".")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn hard_edges_preserve_text_opacity_and_leave_smoothing_on_by_default() {
        let mut spec = json!({"text":"A","size":48,"tracking_em":0.1,"alpha":0.5});
        let draw = |spec| {
            TextPlate::new(spec, Path::new("."))
                .unwrap()
                .render([96, 96], 0.)
                .unwrap()
                .data
        };
        assert!(draw(spec.clone()).iter().any(|p| p.w > 0. && p.w < 0.5));
        spec["antialias"] = json!(false);
        let pixels = draw(spec);
        assert!(pixels.iter().any(|p| p.w == 0.5));
        assert!(pixels.iter().all(|p| p.w == 0. || p.w == 0.5));
    }

    #[test]
    fn signed_tracking_uses_one_gap_between_shaped_clusters() {
        let base = Path::new(".");
        let a = TextPlate::new(json!({"text":"x","size":40,"tracking_em":0.1}), base).unwrap();
        let b = TextPlate::new(json!({"text":"x","size":40,"tracking_em":-0.05}), base).unwrap();
        let sample = "Me\u{301}t";
        let d = a.measure(sample).unwrap() - b.measure(sample).unwrap();
        assert!((d.x - 12.).abs() < 0.01 && d.y == 0.);
        assert!((a.measure("x\nx").unwrap().y - 2. * a.line_height()).abs() < 0.001);
    }

    #[test]
    fn selector_follows_source_order_and_reveals_whole_words() {
        let mut spec = json!({"text":"ONE TWO","font":"mono","size":32,
            "animator":{"opacity":0,"selector":{"basis":"words","end":0.5}}});
        let first = TextPlate::new(spec.clone(), Path::new(".")).unwrap();
        let image = first.render([280, 140], 0.).unwrap();
        let half = |x: usize| {
            image
                .data
                .iter()
                .enumerate()
                .filter(|(i, p)| i % 280 / 140 == x && p.w > 0.)
                .count()
        };
        assert_eq!(half(0), 0);
        assert!(half(1) > 80);
        spec["text"] = json!("Hello");
        spec["animator"]["selector"] = json!({"shape":"ramp_up","end":0.5,"offset":[{"at":0,"value":-0.5},{"at":12,"value":1}]});
        let t = TextPlate::new(spec, Path::new(".")).unwrap();
        assert!(t.animated());
        let visible = t.render([280, 140], 12.).unwrap();
        assert!(visible.data.iter().any(|p| p.w > 0.));
        assert!(
            t.render([280, 140], 0.)
                .unwrap()
                .data
                .iter()
                .all(|p| p.w == 0.)
        );
        assert_eq!(visible.data, t.render([280, 140], 12.).unwrap().data);
    }
}

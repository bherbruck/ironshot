//! Left-to-right placement of visual runs. Each run is shaped in logical
//! order with its own direction, keeping marks, ligatures and joins intact.
use std::sync::Arc;

use rustybuzz::{
    Direction, Face, UnicodeBuffer,
    ttf_parser::{GlyphId, OutlineBuilder},
};
use unicode_bidi::{Level, ParagraphBidiInfo};
use unicode_script::{Script, UnicodeScript};

use super::*;

#[derive(Clone, Copy, Debug, Default)]
pub struct FontSettings {
    /// Face index for a TrueType or OpenType collection.
    pub collection_index: u32,
}

/// A local outline font. Clones share the original font data, and a laid-out
/// [`Text`] owns its geometry even after dropping the font.
#[derive(Clone)]
pub struct Font {
    bytes: Arc<[u8]>,
    index: u32,
}

impl Font {
    pub fn from_bytes(
        data: impl Into<Arc<[u8]>>,
        settings: FontSettings,
    ) -> Result<Self, GraphicsError> {
        let font = Self {
            bytes: data.into(),
            index: settings.collection_index,
        };
        font.face()?;
        Ok(font)
    }

    fn face(&self) -> Result<Face<'_>, GraphicsError> {
        Face::from_slice(&self.bytes, self.index).ok_or(GraphicsError::Font(
            "invalid OpenType data or collection index",
        ))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextDirection {
    /// Infer each line's base direction from its first strong character.
    #[default]
    Auto,
    LeftToRight,
    RightToLeft,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlign {
    /// Left for LTR paragraphs, right for RTL paragraphs.
    #[default]
    Start,
    Center,
    End,
    Left,
    Right,
}

/// Horizontal layout options. The defaults enable OpenType kerning, ligatures
/// and contextual substitutions supported by the supplied fonts.
#[derive(Clone, Default)]
pub struct TextSettings<'a> {
    pub direction: TextDirection,
    pub align: TextAlign,
    /// Optional BCP 47 language, e.g. `Some("tr".parse().unwrap())`.
    pub language: Option<Language>,
    /// OpenType overrides, e.g. `&["-liga".parse().unwrap()]`.
    /// Feature ranges are relative to each shaped run.
    pub features: &'a [Feature],
    /// Additional local fonts in preference order for missing script coverage.
    pub fallbacks: &'a [&'a Font],
    /// Extra horizontal pixels between clusters. Leave at zero for cursive joins.
    pub tracking: f32,
    /// Baseline spacing in pixels. Defaults to the fonts' line metrics.
    pub line_height: Option<f32>,
}

struct Glyph {
    id: GlyphId,
    font: usize,
    origin: Vec2,
}

#[derive(Default)]
struct Line {
    glyphs: Vec<Glyph>,
    width: f32,
    rtl: bool,
}

impl Line {
    fn offset(&self, align: TextAlign, width: f32) -> f32 {
        let extra = width - self.width;
        match align {
            TextAlign::Center => extra * 0.5,
            TextAlign::Right => extra,
            TextAlign::Start if self.rtl => extra,
            TextAlign::End if !self.rtl => extra,
            _ => 0.,
        }
    }
}

// Unicode bidi resolves embedding levels, while the shaper needs a single
// script per run. Common punctuation stays with its neighboring script.
fn script_runs(text: &str) -> Vec<&str> {
    let mut runs = Vec::new();
    let mut start = 0;
    let mut script = None;
    for (index, c) in text.char_indices() {
        let next = c.script();
        if matches!(next, Script::Common | Script::Inherited | Script::Unknown) {
            continue;
        }
        if script.is_some_and(|current| current != next) {
            runs.push(&text[start..index]);
            start = index;
        }
        script = Some(next);
    }
    runs.push(&text[start..]);
    runs
}

fn visual_runs(text: &str, direction: TextDirection) -> (bool, Vec<(&str, bool)>) {
    let level = match direction {
        TextDirection::Auto => None,
        TextDirection::LeftToRight => Some(Level::ltr()),
        TextDirection::RightToLeft => Some(Level::rtl()),
    };
    let bidi = ParagraphBidiInfo::new(text, level);
    let rtl = bidi.paragraph_level.is_rtl();
    if text.is_empty() {
        return (rtl, vec![]);
    }
    let (levels, spans) = bidi.visual_runs(0..text.len());
    let mut runs = Vec::new();
    for span in spans {
        let reversed = levels[span.start].is_rtl();
        let mut scripts = script_runs(&text[span]);
        if reversed {
            scripts.reverse();
        }
        runs.extend(scripts.into_iter().map(|script| (script, reversed)));
    }
    (rtl, runs)
}

fn ignorable(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}')
}

// Prefer one font for an entire script so that a fallback does not split
// a joined word. Only break it up when no single face covers the run.
fn font_runs<'a>(text: &'a str, faces: &[Face<'_>]) -> Vec<(&'a str, usize)> {
    if let Some(index) = faces.iter().position(|face| {
        text.chars()
            .all(|c| ignorable(c) || face.glyph_index(c).is_some())
    }) {
        return vec![(text, index)];
    }
    let mut runs = vec![];
    let mut start = 0;
    let mut font = 0;
    for (index, c) in text.char_indices() {
        if ignorable(c) || c.script() == Script::Inherited {
            continue;
        }
        let next = faces
            .iter()
            .position(|face| face.glyph_index(c).is_some())
            .unwrap_or(0);
        if next != font {
            if start < index {
                runs.push((&text[start..index], font));
            }
            font = next;
            start = index;
        }
    }
    runs.push((&text[start..], font));
    runs
}

fn shape_line(text: &str, faces: &[Face<'_>], px: f32, settings: &TextSettings<'_>) -> Line {
    let (rtl, runs) = visual_runs(text, settings.direction);
    let mut line = Line {
        rtl,
        ..Line::default()
    };
    for (run, reversed) in runs {
        let mut spans = font_runs(run, faces);
        if reversed {
            spans.reverse();
        }
        for (segment, font) in spans {
            let face = &faces[font];
            let scale = px / face.units_per_em() as f32;
            let mut buffer = UnicodeBuffer::new();
            buffer.push_str(segment);
            buffer.set_direction(if reversed {
                Direction::RightToLeft
            } else {
                Direction::LeftToRight
            });
            if let Some(language) = &settings.language {
                buffer.set_language(language.clone());
            }
            buffer.guess_segment_properties();
            let result = rustybuzz::shape(face, settings.features, buffer);
            let mut cluster = None;
            for (info, pos) in result.glyph_infos().iter().zip(result.glyph_positions()) {
                if !line.glyphs.is_empty() && cluster != Some(info.cluster) {
                    line.width += settings.tracking;
                }
                cluster = Some(info.cluster);
                line.glyphs.push(Glyph {
                    id: GlyphId(info.glyph_id as u16),
                    font,
                    origin: vec2(
                        line.width + pos.x_offset as f32 * scale,
                        -(pos.y_offset as f32) * scale,
                    ),
                });
                line.width += pos.x_advance as f32 * scale;
            }
        }
    }
    line
}

// Font outlines use a Y-up coordinate system. Preserve both quadratic
// TrueType contours and cubic CFF contours at subpixel coordinates.
struct Outline<'a> {
    path: &'a mut PathBuilder,
    origin: Vec2,
    scale: f32,
}

impl Outline<'_> {
    fn point(&self, x: f32, y: f32) -> [f32; 2] {
        (self.origin + vec2(x, -y) * self.scale).to_array()
    }
}

impl OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let [x, y] = self.point(x, y);
        self.path.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let [x, y] = self.point(x, y);
        self.path.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let [x1, y1] = self.point(x1, y1);
        let [x, y] = self.point(x, y);
        self.path.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let [x1, y1] = self.point(x1, y1);
        let [x2, y2] = self.point(x2, y2);
        let [x, y] = self.point(x, y);
        self.path.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.path.close();
    }
}

/// Reusable shaped vector outlines. Local (0,0) is the top-left ink corner.
/// Line breaks are explicit. All input is logical Unicode order, including RTL.
#[derive(Clone, Debug)]
pub struct Text {
    path: Arc<Path>,
    size: Vec2,
    rtl: bool,
}

impl Text {
    pub fn new(font: &Font, text: &str, px: f32) -> Result<Self, GraphicsError> {
        Self::layout(font, text, px, &TextSettings::default())
    }

    /// Shape once, then reuse in layers or mattes at any zoom.
    ///
    /// ```no_run
    /// use ironshot::compositor::{Font, Text, TextAlign, TextSettings};
    /// let font = Font::from_bytes(std::fs::read("body.ttf")?, Default::default())?;
    /// let arabic = Font::from_bytes(std::fs::read("arabic.ttf")?, Default::default())?;
    /// let settings = TextSettings {
    ///     align: TextAlign::Center,
    ///     fallbacks: &[&arabic],
    ///     ..Default::default()
    /// };
    /// let caption = Text::layout(&font, "Axial load\nالحمل المحوري", 48., &settings)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn layout(
        font: &Font,
        text: &str,
        px: f32,
        settings: &TextSettings<'_>,
    ) -> Result<Self, GraphicsError> {
        if !(1.0..=1024.0).contains(&px)
            || text.len() > 65536
            || !settings.tracking.is_finite()
            || settings
                .line_height
                .is_some_and(|h| !h.is_finite() || h <= 0.)
        {
            return Err(GraphicsError::Text);
        }
        let faces = std::iter::once(font)
            .chain(settings.fallbacks.iter().copied())
            .map(Font::face)
            .collect::<Result<Vec<_>, _>>()?;
        let leading = settings.line_height.unwrap_or_else(|| {
            faces
                .iter()
                .map(|face| {
                    let height =
                        face.ascender() as f32 - face.descender() as f32 + face.line_gap() as f32;
                    height * px / face.units_per_em() as f32
                })
                .fold(px, f32::max)
        });
        let lines: Vec<_> = text
            .split(['\n', '\u{2028}', '\u{2029}'])
            .flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'))
            .map(|line| shape_line(line, &faces, px, settings))
            .collect();
        let rtl = lines
            .iter()
            .find(|line| !line.glyphs.is_empty())
            .is_some_and(|line| line.rtl);
        let width = lines.iter().map(|line| line.width).fold(0., f32::max);
        let mut path = PathBuilder::new();
        for (i, line) in lines.into_iter().enumerate() {
            let offset = vec2(line.offset(settings.align, width), i as f32 * leading);
            for glyph in line.glyphs {
                let face = &faces[glyph.font];
                let mut outline = Outline {
                    path: &mut path,
                    origin: offset + glyph.origin,
                    scale: px / face.units_per_em() as f32,
                };
                face.outline_glyph(glyph.id, &mut outline);
                if path.len() > 1_000_000 {
                    return Err(GraphicsError::Text);
                }
            }
        }
        let path = path.finish().ok_or(GraphicsError::Text)?;
        let bounds = path.compute_tight_bounds().ok_or(GraphicsError::Text)?;
        if bounds.width() <= 0. || bounds.height() <= 0. {
            return Err(GraphicsError::Text);
        }
        let shift = Transform::from_translate(-bounds.left(), -bounds.top());
        let path = path.transform(shift).ok_or(GraphicsError::Text)?;
        Ok(Self {
            path: Arc::new(path),
            size: vec2(bounds.width(), bounds.height()),
            rtl,
        })
    }

    /// Geometry for custom strokes, fills and masks.
    pub fn outline(&self) -> &Path {
        &self.path
    }

    pub fn size(&self) -> Vec2 {
        self.size
    }

    /// Base direction of the first nonempty line, useful for reveal animations.
    pub fn is_rtl(&self) -> bool {
        self.rtl
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_scripts_are_shaped_in_logical_order_but_placed_visually() {
        let (rtl, runs) = visual_runs("שלום 123", TextDirection::Auto);
        assert!(rtl);
        assert_eq!(runs, [("123", false), ("שלום ", true)]);
        let (rtl, runs) = visual_runs("Latin हिन्दी", TextDirection::Auto);
        assert!(!rtl);
        assert_eq!(runs, [("Latin ", false), ("हिन्दी", false)]);
        let (_, runs) = visual_runs("12", TextDirection::RightToLeft);
        assert_eq!(runs, [("12", false)]);
        assert!(visual_runs("", TextDirection::Auto).1.is_empty());
    }

    #[test]
    fn line_start_tracks_base_direction() {
        let mut line = Line {
            width: 24.,
            ..Line::default()
        };
        assert_eq!(line.offset(TextAlign::Start, 100.), 0.);
        line.rtl = true;
        assert_eq!(line.offset(TextAlign::Start, 100.), 76.);
        assert_eq!(line.offset(TextAlign::End, 100.), 0.);
        assert_eq!(line.offset(TextAlign::Center, 100.), 38.);
    }

    #[test]
    fn scaled_glyph_preserves_subpixel_coverage_and_flips_y() {
        let mut path = PathBuilder::new();
        let mut outline = Outline {
            path: &mut path,
            origin: vec2(0., 1.),
            scale: 0.25,
        };
        outline.move_to(0., 0.);
        outline.line_to(4., 0.);
        outline.line_to(4., 4.);
        outline.line_to(0., 4.);
        outline.close();
        let shape = Shape::Text(Text {
            path: Arc::new(path.finish().unwrap()),
            size: Vec2::ONE,
            rtl: false,
        });
        let mask = shape
            .coverage(3, 2, Affine2::from_translation(vec2(0.5, 1.)))
            .unwrap();
        assert_eq!(&mask.data()[..3], &[0; 3]);
        assert!(mask.data()[3..5].iter().all(|&a| a.abs_diff(128) <= 1));
        assert_eq!(mask.data()[5], 0);
    }

    // Local integration fixture. Set IRONSHOT_LATIN_FONT to Calibri or
    // DejaVu Sans and IRONSHOT_RTL_FONT to Arial or DejaVu Sans.
    #[test]
    #[ignore = "requires user-provided OpenType fonts"]
    fn real_ligatures_kerning_and_arabic_context() {
        let load = |key| {
            let path = std::env::var_os(key).unwrap();
            Font::from_bytes(std::fs::read(path).unwrap(), FontSettings::default()).unwrap()
        };
        let latin = load("IRONSHOT_LATIN_FONT");
        let rtl = load("IRONSHOT_RTL_FONT");
        let faces = [latin.face().unwrap()];
        let standard = TextSettings::default();
        let no_ligatures = TextSettings {
            features: &["-liga".parse().unwrap()],
            ..Default::default()
        };
        let no_kerning = TextSettings {
            features: &["-kern".parse().unwrap()],
            ..Default::default()
        };
        assert!(
            shape_line("fi", &faces, 64., &standard).glyphs.len()
                < shape_line("fi", &faces, 64., &no_ligatures).glyphs.len()
        );
        assert!(
            shape_line("AV", &faces, 64., &standard).width
                < shape_line("AV", &faces, 64., &no_kerning).width
        );
        let faces = [rtl.face().unwrap()];
        let joined = shape_line("بب", &faces, 64., &standard);
        assert!(joined.rtl);
        assert!(Text::new(&rtl, "بب", 64.).unwrap().is_rtl());
        assert_ne!(joined.glyphs[0].id, joined.glyphs[1].id);
        let settings = TextSettings {
            fallbacks: &[&rtl],
            ..Default::default()
        };
        let text = Text::layout(&latin, "AV fi\nالحمل المحوري 123", 64., &settings).unwrap();
        assert!(text.size().y > 64.);
        for separator in ["\r\n", "\r", "\u{2028}", "\u{2029}"] {
            let other = format!("AV fi{separator}الحمل المحوري 123");
            assert_eq!(
                Text::layout(&latin, &other, 64., &settings).unwrap().size(),
                text.size()
            );
        }
        let title = Title::layout(&latin, "AV fi\nالحمل المحوري 123", 480, 270, &settings).unwrap();
        let mut frame = Frame::new(480, 270).unwrap();
        frame.enable_linear();
        title.draw(&mut frame, &Lighting::default(), 0.5).unwrap();
        assert!(
            frame
                .linear()
                .unwrap()
                .iter()
                .any(|rgb| rgb.min_element() > 1.)
        );
        assert!(
            frame
                .rgba()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|rgba| matches!(rgba[3], 0 | 128))
        );
        assert!(Text::new(&rtl, " ", 12.).is_err());
    }
}

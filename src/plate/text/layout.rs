use super::{Spec, Weight};
use anyhow::{Context, Result, ensure};
use rustybuzz::{
    Direction, Face, Feature, UnicodeBuffer,
    ttf_parser::{GlyphId, OutlineBuilder},
};
use sha2::{Digest, Sha256};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{LazyLock, Mutex, Weak},
    time::SystemTime,
};
use std::{path::Path, sync::Arc};
use tiny_skia::PathBuilder;
use unicode_bidi::ParagraphBidiInfo;
use unicode_script::{Script, UnicodeScript};

const MAX_FONT_BYTES: usize = 128 * 1024 * 1024;

pub(super) enum FontSource<'a> {
    #[cfg(not(target_arch = "wasm32"))]
    Files(&'a Path),
    #[cfg(any(target_arch = "wasm32", test))]
    Memory(&'a [u8]),
}

fn local_font(path: &Path) -> Result<()> {
    let name = path.to_string_lossy();
    let disk = matches!(path.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::VerbatimDisk(_)));
    ensure!(
        !name.trim().is_empty()
            && !name.contains('\0')
            && !name.contains("://")
            && !name.starts_with("//")
            && (disk || !name.starts_with(r"\\")),
        "expected a local font file"
    );
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
type FontCache = HashMap<PathBuf, (SystemTime, Weak<[u8]>)>;

// Consecutive captions generally use the same font. Keep font data alive
// only as long as a clip needs it, keyed by local file and modification time.
#[cfg(not(target_arch = "wasm32"))]
fn read_font(path: &Path) -> Result<Arc<[u8]>> {
    static CACHE: LazyLock<Mutex<FontCache>> = LazyLock::new(Mutex::default);
    let meta = path
        .metadata()
        .with_context(|| format!("opening font {}", path.display()))?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_FONT_BYTES as u64,
        "expected an outline font up to 128 MiB"
    );
    let modified = meta.modified()?;
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((stamp, weak)) = cache.get(path)
        && modified == *stamp
        && let Some(data) = weak.upgrade()
    {
        return Ok(data);
    }
    let data: Arc<[u8]> = fs::read(path)?.into();
    ensure!(
        Face::from_slice(&data, 0).is_some(),
        "invalid OpenType font {}",
        path.display()
    );
    cache.retain(|_, (_, v)| v.strong_count() > 0);
    cache.insert(path.to_owned(), (modified, Arc::downgrade(&data)));
    Ok(data)
}

#[cfg(not(target_arch = "wasm32"))]
fn builtin(mono: bool, weight: Weight) -> Result<PathBuf> {
    let bold = matches!(weight, Weight::Bold | Weight::Semibold);
    let windows = if mono {
        "consola.ttf"
    } else {
        match weight {
            Weight::Light => "segoeuil.ttf",
            Weight::Semibold => "seguisb.ttf",
            Weight::Bold => "segoeuib.ttf",
            _ => "segoeui.ttf",
        }
    };
    let linux = if mono {
        "DejaVuSansMono.ttf"
    } else if bold {
        "DejaVuSans-Bold.ttf"
    } else if matches!(weight, Weight::Light) {
        "DejaVuSans-ExtraLight.ttf"
    } else {
        "DejaVuSans.ttf"
    };
    let mac = if mono {
        "Courier New.ttf"
    } else if bold {
        "Arial Bold.ttf"
    } else {
        "Arial.ttf"
    };
    let liberation = if mono {
        "LiberationMono-Regular.ttf"
    } else if bold {
        "LiberationSans-Bold.ttf"
    } else {
        "LiberationSans-Regular.ttf"
    };
    let win = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()))
        .join("Fonts");
    let choices = [
        win.join(windows),
        win.join(if mono {
            "cour.ttf"
        } else if bold {
            "arialbd.ttf"
        } else {
            "arial.ttf"
        }),
        Path::new("/usr/share/fonts/truetype/dejavu").join(linux),
        Path::new("/usr/share/fonts/dejavu").join(linux),
        Path::new("/usr/share/fonts/TTF").join(linux),
        Path::new("/usr/share/fonts/truetype/liberation2").join(liberation),
        Path::new("/usr/share/fonts/truetype/liberation").join(liberation),
        Path::new("/System/Library/Fonts/Supplemental").join(mac),
        PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
    ];
    choices
        .into_iter()
        .find(|p| p.is_file())
        .context("no local system outline font, supply a TTF or OTF path in font")
}

pub(super) struct Fonts {
    data: Vec<Arc<[u8]>>,
    size: f32,
    features: Vec<Feature>,
    pub ascent: f32,
    pub descent: f32,
}

impl Fonts {
    pub fn load(spec: &Spec, source: FontSource<'_>, size: f32, glyphs: bool) -> Result<Self> {
        let name = spec.font.as_deref().unwrap_or("system");
        let built_in = matches!(name, "system" | "mono" | "tabular");
        let weight = spec.weight.unwrap_or_default();
        if built_in {
            ensure!(
                spec.font_sha256.is_none(),
                "font_sha256 requires a custom font"
            );
            ensure!(
                name == "system" || matches!(weight, Weight::Regular),
                "mono and tabular require regular weight"
            );
        } else {
            ensure!(
                spec.weight.is_none(),
                "custom fonts define their own weight"
            );
            local_font(Path::new(name))?;
        }
        let data = match source {
            #[cfg(not(target_arch = "wasm32"))]
            FontSource::Files(base) => {
                let path = if built_in {
                    builtin(name == "mono", weight)?
                } else {
                    let path = base.join(name);
                    local_font(&path)?;
                    path
                };
                let mut data = vec![read_font(&path)?];
                if built_in
                    && let Ok(fallback) = builtin(false, Weight::Regular)
                    && fallback != path
                {
                    data.push(read_font(&fallback)?);
                }
                data
            }
            #[cfg(any(target_arch = "wasm32", test))]
            FontSource::Memory(bytes) => {
                ensure!(
                    bytes.len() <= MAX_FONT_BYTES,
                    "expected an outline font up to 128 MiB"
                );
                vec![Arc::<[u8]>::from(bytes)]
            }
        };
        let primary = &data[0];
        if let Some(digest) = &spec.font_sha256 {
            ensure!(
                *digest == format!("{:x}", Sha256::digest(primary.as_ref())),
                "font_sha256 mismatch for {name}"
            );
        }
        let face = Face::from_slice(primary, 0).context("invalid font")?;
        let scale = size / face.units_per_em() as f32;
        let metric = |units: f32| {
            let px = units * scale;
            if built_in { px.ceil() } else { px }
        };
        let ascent = metric(f32::from(face.ascender()));
        let descent = metric(-f32::from(face.descender()));
        let mut features = Vec::new();
        if name == "tabular" {
            features.extend(["tnum", "-kern"].map(|tag| tag.parse::<Feature>().unwrap()));
        }
        if glyphs {
            features.extend(["-liga", "-clig"].map(|tag| tag.parse::<Feature>().unwrap()));
        }
        Ok(Self {
            data,
            size,
            features,
            ascent,
            descent,
        })
    }

    pub fn shape(&self, text: &str) -> Result<Vec<Line>> {
        let faces: Vec<_> = self
            .data
            .iter()
            .map(|bytes| Face::from_slice(bytes, 0).expect("validated font"))
            .collect();
        let mut budget = 1_000_000;
        text.split('\n')
            .map(|line| self.line(line, &faces, &mut budget))
            .collect()
    }

    fn line(&self, line: &str, faces: &[Face<'_>], budget: &mut usize) -> Result<Line> {
        let mut out = Line::default();
        if line.is_empty() {
            return Ok(out);
        }
        let bidi = ParagraphBidiInfo::new(line, None);
        let (levels, spans) = bidi.visual_runs(0..line.len());
        let mut pen = 0.;
        for span in spans {
            let rtl = levels[span.start].is_rtl();
            let mut runs = Vec::new();
            let (mut start, mut font, mut script) = (span.start, 0, None);
            for (offset, c) in line[span.clone()].char_indices() {
                let index = span.start + offset;
                let next = c.script();
                let common = matches!(next, Script::Inherited | Script::Common | Script::Unknown);
                let fid = if next == Script::Inherited {
                    font
                } else {
                    faces
                        .iter()
                        .position(|f| f.glyph_index(c).is_some())
                        .unwrap_or(0)
                };
                if index > start && (font != fid || !common && script.is_some_and(|s| s != next)) {
                    runs.push((start..index, font));
                    start = index;
                    script = None;
                }
                if !common {
                    script = Some(next);
                }
                font = fid;
            }
            runs.push((start..span.end, font));
            if rtl {
                runs.reverse();
            }
            for (range, face_id) in runs {
                let face = &faces[face_id];
                let scale = self.size / face.units_per_em() as f32;
                let mut buffer = UnicodeBuffer::new();
                buffer.push_str(&line[range.clone()]);
                buffer.set_direction(if rtl {
                    Direction::RightToLeft
                } else {
                    Direction::LeftToRight
                });
                buffer.guess_segment_properties();
                let shaped = rustybuzz::shape(face, &self.features, buffer);
                let info = shaped.glyph_infos();
                let positions = shaped.glyph_positions();
                let mut i = 0;
                while i < info.len() {
                    let id = info[i].cluster;
                    let source = range.start + id as usize;
                    let x = pen;
                    let mut path = PathBuilder::new();
                    while i < info.len() && info[i].cluster == id {
                        let pos = positions[i];
                        let mut outline = Outline {
                            path: &mut path,
                            scale,
                            x: pen - x + pos.x_offset as f32 * scale,
                            y: -(pos.y_offset as f32) * scale,
                        };
                        face.outline_glyph(GlyphId(info[i].glyph_id as u16), &mut outline);
                        pen += pos.x_advance as f32 * scale;
                        i += 1;
                    }
                    *budget = budget
                        .checked_sub(path.len())
                        .context("text outline exceeds complexity limit")?;
                    out.clusters.push(Cluster {
                        path: path.finish(),
                        source,
                        x,
                        advance: pen - x,
                        ..Default::default()
                    });
                }
            }
        }
        // Select in source order even though paths are placed in visual order.
        let mut logical: Vec<_> = out.clusters.iter_mut().collect();
        logical.sort_by_key(|c| c.source);
        let mut in_word = false;
        for (rank, c) in logical.into_iter().enumerate() {
            c.rank = rank;
            let space = line[c.source..].starts_with(char::is_whitespace);
            if !space {
                if !in_word {
                    out.words += 1;
                }
                c.word = Some(out.words - 1);
                c.visible = Some(out.visible);
                out.visible += 1;
            }
            in_word = !space;
        }
        Ok(out)
    }
}

#[derive(Default)]
pub(super) struct Line {
    pub clusters: Vec<Cluster>,
    pub words: usize,
    pub visible: usize,
}

impl Line {
    pub fn span(&self, gap: f32) -> (f32, f32) {
        let (mut left, mut right) = (0f32, 0f32);
        for (i, c) in self.clusters.iter().enumerate() {
            let x = c.x + i as f32 * gap;
            left = left.min(x);
            right = right.max(x + c.advance);
        }
        (left, right - left)
    }
}

#[derive(Default)]
pub(super) struct Cluster {
    pub path: Option<tiny_skia::Path>,
    source: usize,
    pub rank: usize,
    pub visible: Option<usize>,
    pub word: Option<usize>,
    pub x: f32,
    pub advance: f32,
}

// Leave each cluster in baseline-local coordinates for animation.
struct Outline<'a> {
    path: &'a mut PathBuilder,
    scale: f32,
    x: f32,
    y: f32,
}

impl OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path
            .move_to(self.x + self.scale * x, self.y - self.scale * y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path
            .line_to(self.x + self.scale * x, self.y - self.scale * y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.path.quad_to(
            self.x + self.scale * x1,
            self.y - self.scale * y1,
            self.x + self.scale * x,
            self.y - self.scale * y,
        );
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.path.cubic_to(
            self.x + self.scale * x1,
            self.y - self.scale * y1,
            self.x + self.scale * x2,
            self.y - self.scale * y2,
            self.x + self.scale * x,
            self.y - self.scale * y,
        );
    }
    fn close(&mut self) {
        self.path.close();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::super::TextPlate;
    use super::*;
    use serde_json::json;

    #[test]
    fn supplied_font_data_matches_native_layout_and_animated_coverage() -> Result<()> {
        let path = builtin(false, Weight::Regular)?;
        let bytes = fs::read(&path)?;
        let mut spec = json!({
            "type": "text", "text": "AXIS 24", "size": 28,
            "font": path, "font_sha256": format!("{:x}", Sha256::digest(&bytes)),
            "tracking_em": 0.12,
            "animator":{"rotation":[{"at":0,"value":0},{"at":8,"value":30}]}
        });
        let native = TextPlate::new(spec.clone(), Path::new("."))?;
        spec["font"] = json!("uploaded/axis.ttf");
        let memory = TextPlate::from_bytes(spec.clone(), &bytes)?;
        assert_eq!(native.measure("AXIS 24")?, memory.measure("AXIS 24")?);
        assert!(memory.animated());
        for time in [8., 0., 3.5] {
            let pixels = memory.render([300, 96], time)?.data;
            assert!(pixels.iter().any(|p| p.w > 0.));
            assert_eq!(pixels, native.render([300, 96], time)?.data);
        }
        spec["font_sha256"] = json!("0".repeat(64));
        assert!(TextPlate::from_bytes(spec, &bytes).is_err());
        Ok(())
    }

    #[test]
    fn supplied_faces_keep_symbolic_font_rules() -> Result<()> {
        let bytes = fs::read(builtin(false, Weight::Regular)?)?;
        for name in ["system", "mono", "tabular"] {
            let spec = json!({"text":"24","font":name,"weight":"regular"});
            let face = TextPlate::from_bytes(spec, &bytes)?;
            assert!(face.measure("24")?.x > 0.);
        }
        TextPlate::from_bytes(json!({"text":"24","weight":"semibold"}), &bytes)?;
        for bad in [
            json!({"text":"24","font":"mono","weight":"bold"}),
            json!({"text":"24","font":"system","font_sha256":"0".repeat(64)}),
            json!({"text":"24","font":"custom.ttf","weight":"regular"}),
            json!({"text":"24","font":"https://example.com/font.ttf"}),
            json!({"text":"24","font":" "}),
            json!({"text":"24","size":-1}),
        ] {
            assert!(TextPlate::from_bytes(bad, &bytes).is_err());
        }
        assert!(TextPlate::from_bytes(json!({"text":"24"}), b"invalid").is_err());
        Ok(())
    }
}

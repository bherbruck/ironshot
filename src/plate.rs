//! Local stills, numbered sequences and video for a timeline clip.
//! Pixels are premultiplied and scene-linear until the final frame write.
mod child;
pub(crate) mod generator;
pub(crate) mod groups;
pub(crate) mod ramp;
mod text;
pub(crate) use text::TextPlate;
mod effects;
pub(crate) mod transform;
pub(crate) use child::{Child, Children, Clock};
use ironshot::glam::Affine2;
use std::{cell::RefCell, rc::Rc};
pub(crate) use transform::{FitAlign, Transform};
mod matte;
pub(super) use matte::Selection;
mod relight;
pub(super) mod studio;
mod video;
pub(crate) fn custom_font(spec: &serde_json::Value) -> Option<&str> {
    spec["font"]
        .as_str()
        .filter(|s| spec["type"] == "text" && !matches!(*s, "system" | "mono" | "tabular"))
}
pub(super) use relight::Adjustments;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use ironshot::{
    Frame,
    animation::FrameRate,
    glam::{Vec2, Vec3, Vec4, vec2, vec4},
};
use rayon::prelude::*;
use serde::Deserialize;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Fit {
    #[default]
    Contain,
    Cover,
    Stretch,
}

pub(super) type Luts = Rc<std::collections::BTreeMap<String, ironshot::post::Lut>>;
pub(super) fn load_luts(
    base: &Path,
    files: std::collections::BTreeMap<String, PathBuf>,
) -> Result<Luts> {
    use std::collections::BTreeMap;
    let mut cache: BTreeMap<PathBuf, ironshot::post::Lut> = BTreeMap::new();
    let mut luts = BTreeMap::new();
    for (name, file) in files {
        let path = base.join(file);
        check_file(&path)?;
        ensure!(
            extension(&path) == "cube" && path.metadata()?.len() <= 12 * 1024 * 1024,
            "expected a .cube file up to 12 MiB"
        );
        let path = path.canonicalize()?;
        if !cache.contains_key(&path) {
            ensure!(cache.len() < 4, "more than four distinct LUTs");
            let lut = ironshot::post::Lut::parse(&std::fs::read_to_string(&path)?)?;
            ensure!(lut.valid_project_cube(), "invalid 3D LUT");
            cache.insert(path.clone(), lut);
        }
        luts.insert(name, cache[&path].clone());
    }
    Ok(Rc::new(luts))
}

pub(super) enum Generator {
    Text(Box<TextPlate>),
    Vector(serde_json::Value),
}
impl Generator {
    pub fn new(spec: serde_json::Value, base: &Path) -> Result<Self> {
        Ok(if spec["type"] == "text" {
            Self::Text(Box::new(TextPlate::new(spec, base)?))
        } else {
            generator::validate(&spec)?;
            Self::Vector(spec)
        })
    }
    fn draw(&self, frame: f64, size: [u32; 2], placement: &Placement) -> Result<Pixels> {
        let [x, y, w, h] = placement.rect.unwrap_or([0., 0., 1., 1.]);
        let out = Vec2::from_array(size.map(|x| x as f32));
        let area = vec2(w, h) * out;
        let canvas = Vec2::from_array(placement.canvas.unwrap_or(size).map(|x| x as f32));
        match self {
            Self::Text(text) => text.render(
                (canvas * vec2(w, h))
                    .round()
                    .max(Vec2::ONE)
                    .as_uvec2()
                    .to_array(),
                frame,
            ),
            Self::Vector(spec) if spec["type"] == "path" => {
                generator::render_canvas(spec, frame, area, out / canvas, vec2(x, y) * out, size)
            }
            Self::Vector(spec) => generator::render(spec, frame, area, out / canvas),
        }
    }
}

struct Layer<'a> {
    backdrop: &'a Frame,
    parent: Affine2,
    full_canvas: bool,
}
pub(super) struct Settings {
    pub ramp: Option<serde_json::Value>,
    pub luts: Luts,
    pub generator: Option<Generator>,
    pub child: Option<Rc<RefCell<Child>>>,
    pub clock: Option<Clock>,
    pub canvas: Option<[u32; 2]>,
    pub transform: Option<Transform>,
    pub effects: Vec<serde_json::Value>,
    pub fit_align: Option<FitAlign>,
    pub exposure: f32,
    pub span: std::ops::Range<u32>,
    pub relight: Adjustments,
    pub matte: Option<Selection>,
    pub exr_pass: Option<String>,
    pub fit: Fit,
    pub position: [f32; 2],
    pub scale: f32,
    pub rate: FrameRate,
    pub rect: Option<[f32; 4]>,
    pub solid: Option<[f32; 4]>,
    pub files: Option<Vec<PathBuf>>,
    pub first: u32,
    pub offset: f64,
}

enum Media {
    Generated(Generator),
    Composition(Rc<RefCell<Child>>),
    Solid(Vec4),
    Files(Vec<PathBuf>),
    Still(PathBuf),
    Sequence {
        path: PathBuf,
        pattern: String,
        first: u32,
    },
    Movie(video::Decoder),
}

struct Placement {
    luts: Luts,
    transform: Transform,
    fit_align: FitAlign,
    canvas: Option<[u32; 2]>,
    effects: Vec<serde_json::Value>,
    gain: f32,
    rect: Option<[f32; 4]>,
    fit: Fit,
    center: Vec2,
    scale: f32,
}

pub(super) struct Plate {
    ramp: Option<ramp::Ramp>,
    start: u32,
    clock: Option<Clock>,
    placement: Placement,
    relight: relight::Relight,
    exr_pass: Option<String>,
    media: Media,
    rate: FrameRate,
    offset: Duration,
    duration: Duration,
    cache: Option<(u64, Pixels)>,
}

impl Plate {
    pub fn new(path: PathBuf, settings: Settings, duration: Duration) -> Result<Self> {
        let center = Vec2::from_array(settings.position);
        ensure!(
            (-32.0..=32.0).contains(&settings.exposure),
            "plate_exposure must be in -32..32 stops"
        );
        ensure!(
            center.is_finite() && settings.scale.is_finite() && settings.scale > 0.,
            "plate position must be finite and scale must be positive"
        );
        let span = settings.span.end - settings.span.start;
        let transform = settings.transform.unwrap_or_default();
        transform.validate(span)?;
        ensure!(
            settings.fit_align.is_none() || settings.solid.is_none(),
            "fit_align requires a movie, image or composition"
        );
        let fit_align = settings.fit_align.unwrap_or_default();
        fit_align.validate(settings.fit)?;
        effects::validate(&settings.effects, span, &settings.luts)?;
        ensure!(
            settings
                .canvas
                .is_none_or(|s| s.into_iter().all(|x| (1..=8192).contains(&x))),
            "invalid plate_canvas"
        );
        let rate = settings
            .child
            .as_ref()
            .map_or(settings.rate, |c| c.borrow().rate());
        let ramp = settings
            .ramp
            .map(|v| -> Result<_> {
                let c = settings.clock.context("plate_ramp requires plate_clock")?;
                ensure!(
                    !c.pictures
                        && c.speed == (1, 1)
                        && settings.child.is_none()
                        && settings.generator.is_none()
                        && settings.solid.is_none(),
                    "invalid source for plate_ramp"
                );
                let ramp =
                    ramp::Ramp::new(v, FrameRate::new(c.rate[0], c.rate[1])?, c.first, span)?;
                let (start, end) = ramp.bounds();
                ensure!(start <= end, "invalid ramp bounds");
                if let Some(files) = &settings.files {
                    ramp.check_source(files.len() as u64)?;
                }
                Ok(ramp)
            })
            .transpose()?;
        if ramp.is_none()
            && let Some(clock) = settings.clock
        {
            let last = rate.frame_at(clock.time(0)?.max(clock.time(span - 1)?));
            if let Some(child) = &settings.child {
                ensure!(last < child.borrow().len(), "clip exceeds composition");
            }
            if let Some(files) = &settings.files {
                ensure!(last < files.len() as u64, "clip exceeds plate_files");
            }
        }
        if let Some([x, y, w, h]) = settings.rect {
            ensure!(
                [x, y, w, h].into_iter().all(f32::is_finite) && w > 0. && h > 0.,
                "invalid plate_rect"
            );
        }
        let offset = Duration::try_from_secs_f64(settings.offset)
            .context("plate offset must be finite and nonnegative")?;
        ensure!(
            offset.as_nanos() + duration.as_nanos() <= u128::from(u64::MAX),
            "plate timestamps must fit in 64-bit nanoseconds"
        );
        let ext = extension(&path);
        ensure!(
            settings.relight.is_empty() || (ext == "exr" && settings.exr_pass.is_none()),
            "relight requires a multilayer EXR plate without exr_pass"
        );
        ensure!(
            settings.matte.is_none() || (ext == "exr" && settings.exr_pass.is_none()),
            "matte requires a multilayer EXR plate without exr_pass"
        );
        let relight = relight::Relight::new(
            settings.span.start,
            settings.span.end,
            settings.relight,
            settings.matte,
        )?;
        ensure!(
            settings.exr_pass.as_deref().is_none_or(|pass| ext == "exr"
                && !pass.is_empty()
                && pass.len() <= 255
                && pass.is_ascii()),
            "exr_pass requires an EXR plate and a valid pass name"
        );
        let image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "exr" | "hdr");
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("expected a UTF-8 plate file name")?;
        let media = if let Some(generator) = settings.generator {
            ensure!(settings.first == 0, "first requires a sequence");
            Media::Generated(generator)
        } else if let Some(child) = settings.child {
            ensure!(settings.first == 0, "first requires a sequence");
            Media::Composition(child)
        } else if let Some([r, g, b, a]) = settings.solid {
            ensure!(
                [r, g, b, a].into_iter().all(|v| (0.0..=1.).contains(&v)) && settings.first == 0,
                "invalid solid"
            );
            Media::Solid(vec4(r * a, g * a, b * a, a))
        } else if let Some(files) = settings.files {
            ensure!(image && settings.first == 0, "invalid plate_files");
            for p in &files {
                ensure!(extension(p) == ext, "inconsistent sequence extensions");
                check_file(p)?;
            }
            Media::Files(files)
        } else if let Some(begin) = name.find('#') {
            let width = name[begin..].bytes().take_while(|&c| c == b'#').count();
            ensure!(
                image && width <= 12 && !name[begin + width..].contains('#'),
                "sequence names require one group of 1 to 12 # characters and an image extension"
            );
            let pattern = name[begin..begin + width].to_owned();
            Media::Sequence {
                path,
                pattern,
                first: settings.first,
            }
        } else {
            ensure!(
                settings.first == 0,
                "first applies only to numbered image sequences"
            );
            check_file(&path)?;
            if image {
                Media::Still(path)
            } else if matches!(
                ext.as_str(),
                "mov" | "mp4" | "m4v" | "mkv" | "webm" | "avi" | "gif"
            ) {
                Media::Movie(video::Decoder::new(
                    path,
                    rate,
                    settings.clock.is_some_and(|clock| clock.pictures),
                ))
            } else {
                bail!("unsupported plate extension {ext:?}");
            }
        };
        Ok(Self {
            ramp,
            relight,
            exr_pass: settings.exr_pass,
            media,
            start: settings.span.start,
            clock: settings.clock,
            placement: Placement {
                luts: settings.luts,
                fit_align,
                transform,
                canvas: settings.canvas,
                effects: settings.effects,
                rect: settings.rect,
                gain: settings.exposure.exp2(),
                fit: settings.fit,
                center,
                scale: settings.scale,
            },
            rate,
            offset,
            duration,
            cache: None,
        })
    }

    pub fn release(&mut self) {
        self.relight.clear();
        self.cache = None;
        if let Media::Movie(movie) = &mut self.media {
            movie.release();
        }
    }

    pub fn render(
        &mut self,
        renderer: &mut crate::Backend,
        index: u64,
        position: Duration,
        output_frame: f64,
        backdrop: &Frame,
        parent: Affine2,
    ) -> Result<Frame> {
        let size = [backdrop.width(), backdrop.height()];
        // A remap may sample exactly 100%, i.e. the exclusive end of a shot.
        // Clamp to the last instant and tolerate fractional frame timestamps
        // rounded down once by the timeline and once by the remap.
        let t = position
            .saturating_add(Duration::from_nanos(1))
            .min(self.duration.saturating_sub(Duration::from_nanos(2)));
        let local_frame = output_frame - f64::from(self.start);
        let source_frame = self.clock.map_or(local_frame, |c| {
            f64::from(c.first) + local_frame * c.speed.0 as f64 / f64::from(c.speed.1)
        });
        let full_canvas =
            matches!(&self.media,Media::Generated(Generator::Vector(v)) if v["type"]=="path");
        let index = if let Media::Generated(generator) = &self.media {
            let animated = match generator {
                Generator::Text(text) => text.animated(),
                Generator::Vector(v) => {
                    v["type"] == "path"
                        && (v["commands"][0].is_object()
                            || v["trim_start"].is_array()
                            || v["trim_end"].is_array())
                }
            };
            if !animated { 0 } else { source_frame.to_bits() }
        } else if matches!(self.media, Media::Still(_) | Media::Solid(_)) {
            0
        } else if let Some(clock) = self.clock {
            let delta = index
                .checked_sub(self.start.into())
                .context("clock before clip")?;
            if let Some(ramp) = &self.ramp {
                self.rate.frame_at(ramp.time(delta.try_into()?)?)
            } else if clock.pictures {
                u64::from(clock.first)
                    .checked_add(delta)
                    .context("picture index overflow")?
            } else {
                self.rate.frame_at(clock.time(delta.try_into()?)?)
            }
        } else {
            self.rate.frame_at(
                self.offset
                    .checked_add(t)
                    .context("plate timestamp overflow")?,
            )
        };
        if self
            .cache
            .as_ref()
            .is_none_or(|(cached, _)| *cached != index)
        {
            self.cache = None;
            let pixels = match &mut self.media {
                Media::Generated(g) => g.draw(source_frame, size, &self.placement)?,
                Media::Composition(child) => child.borrow_mut().picture(index, renderer)?,
                Media::Solid(c) => Pixels {
                    width: 1,
                    height: 1,
                    data: vec![*c],
                },
                Media::Files(files) => self.relight.read(
                    files
                        .get(usize::try_from(index)?)
                        .context("frame outside plate_files")?,
                    self.exr_pass.as_deref(),
                )?,
                Media::Still(path) => self.relight.read(path, self.exr_pass.as_deref())?,
                Media::Sequence {
                    path,
                    pattern,
                    first,
                } => {
                    let number = index
                        .checked_add(u64::from(*first))
                        .context("sequence index overflow")?;
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .context("expected a UTF-8 sequence file name")?
                        .replace(
                            pattern.as_str(),
                            &format!("{number:0width$}", width = pattern.len()),
                        );
                    self.relight
                        .read(&path.with_file_name(name), self.exr_pass.as_deref())?
                }
                Media::Movie(movie) => movie.read(index)?,
            };
            self.cache = Some((index, pixels));
        }
        self.cache.as_ref().unwrap().1.frame(
            size,
            &self.placement,
            local_frame,
            &self.relight.deltas(output_frame),
            Layer {
                backdrop,
                parent,
                full_canvas,
            },
        )
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn check_file(path: &Path) -> Result<()> {
    let name = path.to_string_lossy();
    // Windows canonicalization returns a verbatim disk prefix for local
    // assets. Accept that specific prefix while still rejecting UNC paths.
    let disk = matches!(path.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::VerbatimDisk(_)));
    ensure!(
        !name.contains("://") && !name.starts_with("//") && (disk || !name.starts_with(r"\\")),
        "only local plate files are supported"
    );
    ensure!(path.is_file(), "missing local plate {}", path.display());
    Ok(())
}

fn check_size(w: usize, h: usize) -> Result<()> {
    ensure!(
        (1..=8192).contains(&w) && (1..=8192).contains(&h) && w * h <= 33_554_432,
        "plate dimensions {w}x{h} exceed the 8192-pixel side or 32-megapixel limit"
    );
    Ok(())
}

struct Pixels {
    width: usize,
    height: usize,
    data: Vec<Vec4>,
}

impl Pixels {
    fn from_frame(frame: &Frame) -> Option<Self> {
        let data = frame
            .linear()?
            .iter()
            .zip(frame.rgba().as_chunks::<4>().0)
            .map(|(&rgb, rgba)| {
                let a = f32::from(rgba[3]) / 255.;
                (rgb * a).extend(a)
            })
            .collect();
        Some(Self {
            data,
            width: frame.width() as usize,
            height: frame.height() as usize,
        })
    }
    fn read(path: &Path, pass: Option<&str>) -> Result<Self> {
        check_file(path)?;
        Self::decode(path, pass).with_context(|| format!("decoding plate {}", path.display()))
    }

    fn decode(path: &Path, pass: Option<&str>) -> Result<Self> {
        let ext = extension(path);
        let pixels = if ext == "exr" {
            use exr::prelude::{MetaData, read, traits::*};
            let headers = MetaData::read_from_file(path, false)?.headers;
            for header in &headers {
                check_size(header.layer_size.width(), header.layer_size.height())?;
            }
            let channels = headers
                .iter()
                .flat_map(|h| &h.channels.list)
                .map(|c| c.name.to_string())
                .collect::<std::collections::BTreeSet<_>>();
            let loader = read()
                .no_deep_data()
                .largest_resolution_level()
                .specific_channels();
            if let Some(channel) = pass.filter(|name| channels.contains(*name)) {
                loader
                    .required(channel)
                    .collect_pixels(
                        |size, _| Self {
                            width: size.width(),
                            height: size.height(),
                            data: vec![Vec4::ZERO; size.area()],
                        },
                        |dst, p, (v,): (f32,)| {
                            dst.data[p.y() * dst.width + p.x()] = vec4(v, v, v, 1.);
                        },
                    )
                    .first_valid_layer()
                    .all_attributes()
                    .from_file(path)?
                    .layer_data
                    .channel_data
                    .pixels
            } else {
                let prefix = match pass {
                    Some(name) => format!("{name}."),
                    None if channels.contains("R") => String::new(),
                    None => channels
                        .iter()
                        .find_map(|name| name.strip_suffix("Combined.R"))
                        .map(|s| format!("{s}Combined."))
                        .context("EXR has no RGB or Combined pass")?,
                };
                let components = if !channels.contains(&format!("{prefix}R"))
                    && channels.contains(&format!("{prefix}X"))
                {
                    ["X", "Y", "Z", "A"]
                } else {
                    ["R", "G", "B", "A"]
                };
                let [r, g, b, a] = components.map(|c| format!("{prefix}{c}"));
                let image = loader
                    .required(r.as_str())
                    .required(g.as_str())
                    .required(b.as_str())
                    .optional(a.as_str(), 1.0f32)
                    .collect_pixels(
                        |size, _| Self {
                            width: size.width(),
                            height: size.height(),
                            data: vec![Vec4::ZERO; size.area()],
                        },
                        |dst, p, (r, g, b, a): (f32, f32, f32, f32)| {
                            dst.data[p.y() * dst.width + p.x()] = if a == 0. {
                                Vec4::ZERO
                            } else {
                                vec4(r, g, b, a)
                            };
                        },
                    )
                    .first_valid_layer()
                    .all_attributes()
                    .from_file(path)?;
                image.layer_data.channel_data.pixels
            }
        } else {
            let (w, h) = image::image_dimensions(path)?;
            check_size(w as usize, h as usize)?;
            let mut reader = image::ImageReader::open(path)?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(w);
            limits.max_image_height = Some(h);
            limits.max_alloc = Some(512 * 1024 * 1024);
            reader.limits(limits);
            let source = reader.decode()?.into_rgba32f();
            let data = source
                .pixels()
                .map(|p| {
                    let [r, g, b, a] = p.0;
                    let decode = |v: f32| {
                        if ext == "hdr" {
                            v
                        } else if v <= 0.04045 {
                            v / 12.92
                        } else {
                            ((v + 0.055) / 1.055).powf(2.4)
                        }
                    };
                    vec4(decode(r) * a, decode(g) * a, decode(b) * a, a)
                })
                .collect();
            Self {
                width: w as usize,
                height: h as usize,
                data,
            }
        };
        ensure!(
            pixels
                .data
                .iter()
                .all(|p| p.is_finite() && (0.0..=1.0).contains(&p.w)),
            "plate contains nonfinite values or alpha outside [0,1]"
        );
        Ok(pixels)
    }

    fn sample(&self, uv: Vec2) -> Vec4 {
        if !uv.is_finite() || uv.min_element() < 0. || uv.max_element() >= 1. {
            return Vec4::ZERO;
        }
        let extent = vec2(self.width as f32, self.height as f32);
        let p = (uv * extent - Vec2::splat(0.5)).clamp(Vec2::ZERO, extent - Vec2::ONE);
        let [x, y] = p.floor().as_uvec2().to_array().map(|v| v as usize);
        let f = p.fract();
        let row = |y: usize| {
            let offset = y * self.width;
            self.data[offset + x].lerp(self.data[offset + (x + 1).min(self.width - 1)], f.x)
        };
        row(y).lerp(row((y + 1).min(self.height - 1)), f.y)
    }

    fn frame(
        &self,
        [w, h]: [u32; 2],
        placement: &Placement,
        local_frame: f64,
        gains: &[(&Pixels, Vec3)],
        layer: Layer<'_>,
    ) -> Result<Frame> {
        let mut frame = Frame::new(w, h)?;
        frame.enable_linear();
        let out = vec2(w as f32, h as f32);
        let source = vec2(self.width as f32, self.height as f32);
        let Placement {
            fit,
            center,
            scale,
            gain,
            rect,
            ..
        } = *placement;
        let [x, y, rw, rh] = rect.unwrap_or([0., 0., 1., 1.]);
        let corner = out * vec2(x, y);
        let area = out * vec2(rw, rh);
        let ratio = area / source;
        let extent = scale
            * match fit {
                Fit::Contain => source * ratio.min_element(),
                Fit::Cover => source * ratio.max_element(),
                Fit::Stretch => area,
            };
        let align = placement.fit_align.sample(local_frame);
        let origin = corner + area * (center - Vec2::splat(0.5)) + (area - extent) * align;
        let authored = placement.canvas.unwrap_or([w, h]);
        let canvas = Vec2::from_array(authored.map(|x| x as f32));
        let pixels = canvas / out;
        let inverse =
            placement
                .transform
                .inverse(local_frame, corner * pixels, area * pixels, canvas)
                * layer.parent;
        let opacity = placement.transform.opacity(local_frame);
        let has_effects = !placement.effects.is_empty();
        let lookup = if has_effects {
            Affine2::IDENTITY
        } else {
            inverse
        };
        let coverage = if has_effects { 1. } else { opacity };
        let crop = rect.is_some() || placement.canvas.is_some() || inverse != Affine2::IDENTITY;
        ensure!(
            origin.is_finite() && extent.is_finite() && extent.min_element() > 0.,
            "plate placement exceeds floating-point range"
        );
        let native = inverse == Affine2::IDENTITY
            && rect.is_none()
            && extent == source
            && out == source
            && origin == Vec2::ZERO;
        let planes = frame.planes_mut();
        // Timeline grades once after blending. It only consumes linear RGB
        // and the alpha byte, so the intermediate RGB bytes need no encoding.
        planes
            .linear
            .unwrap()
            .par_iter_mut()
            .zip(planes.rgba.par_chunks_exact_mut(4))
            .enumerate()
            .for_each(|(i, (rgb, rgba))| {
                let at = |image: &Pixels| {
                    if native {
                        image.data[i]
                    } else {
                        let p = vec2((i % w as usize) as f32 + 0.5, (i / w as usize) as f32 + 0.5);
                        let p = lookup.transform_point2(p * pixels) / pixels;
                        if layer.full_canvas {
                            return image.sample(p / out);
                        }
                        if crop && (p.cmplt(corner).any() || p.cmpge(corner + area).any()) {
                            return Vec4::ZERO;
                        }
                        image.sample((p - origin) / extent)
                    }
                };
                let sample = at(self);
                if sample.w > 0. {
                    let mut color = sample.truncate();
                    for &(layer, delta) in gains {
                        color += at(layer).truncate() * delta;
                    }
                    *rgb = (color / sample.w) * gain;
                    rgba[3] = (sample.w * coverage * 255.).round() as u8;
                }
            });
        if !placement.effects.is_empty() {
            effects::apply(
                &mut frame,
                &placement.effects,
                local_frame,
                [origin.x, origin.y, extent.x, extent.y],
                authored,
                inverse,
                opacity,
                &placement.luts,
                Some(layer.backdrop),
            )?;
        }
        Ok(frame)
    }
}

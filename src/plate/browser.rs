//! Stream browser video, stills and generated layers through the native compositor.
mod composite;
mod shutter;
use super::*;
use crate::{
    Lighting, ToneMap,
    browser::bindings::{LinearPlate, Player},
};
use anyhow::{Context, bail};
use composite::{Composite, Info};
use groups::{Group, Groups};
use serde_json::Value;
use shutter::Shutter;
use std::{collections::BTreeMap, sync::OnceLock};
use wasm_bindgen::{Clamped, prelude::*};
use web_sys::ImageData;

#[derive(Deserialize)]
struct Spec {
    length: u32,
    fit: Fit,
    scale: f32,
    position: [f32; 2],
    plate_rect: Option<[f32; 4]>,
    plate_canvas: Option<[u32; 2]>,
    pin: Option<Value>,
    plate_exposure: f32,
    #[serde(default)]
    transform: Transform,
    #[serde(default)]
    fit_align: FitAlign,
    #[serde(default)]
    effects: Vec<Value>,
    generator: Option<Value>,
}

struct Picture {
    label: Option<([u32; 2], Pixels)>,
    placement: Placement,
    generator: Option<Generator>,
}
impl Picture {
    fn compile(spec: Spec, font: &[u8], luts: Luts) -> Result<Self> {
        let Spec {
            length,
            fit,
            scale,
            position,
            plate_rect: rect,
            plate_canvas: canvas,
            pin,
            plate_exposure,
            transform,
            fit_align,
            effects,
            generator,
        } = spec;
        let center = Vec2::from_array(position);
        ensure!(
            length > 0
                && center.is_finite()
                && scale.is_finite()
                && scale > 0.
                && (-32.0..=32.0).contains(&plate_exposure),
            "invalid plate settings"
        );
        if let Some(size) = canvas {
            check_size(size[0] as _, size[1] as _)?;
        }
        if let Some([x, y, w, h]) = rect {
            ensure!(
                [x, y, w, h].into_iter().all(f32::is_finite) && w > 0. && h > 0.,
                "invalid rectangle"
            );
        }
        transform.validate(length)?;
        fit_align.validate(fit)?;
        effects::validate(&effects, length, &luts)?;
        let generator = match generator {
            Some(v) if v["type"] == "text" => {
                ensure!(font.len() <= 32 << 20, "font exceeds 32 MiB");
                Some(Generator::Text(Box::new(TextPlate::from_bytes(v, font)?)))
            }
            Some(v) => {
                generator::validate(&v)?;
                Some(Generator::Vector(v))
            }
            None => None,
        };
        Ok(Self {
            label: None,
            placement: Placement {
                pin: tracked::compile(pin.as_ref(), length, canvas, effects.len())?,
                luts,
                transform,
                fit_align,
                canvas,
                effects,
                gain: plate_exposure.exp2(),
                rect,
                fit,
                center,
                scale,
            },
            generator,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Project {
    groups: BTreeMap<String, Group>,
    group_canvas: Option<[u32; 2]>,
    spans: Vec<(u32, u32, usize, Option<String>)>,
}

#[derive(Deserialize)]
struct Draw {
    #[serde(flatten)]
    info: Info,
    local: f64,
    source: f64,
}

fn error(e: impl std::fmt::Display) -> JsValue {
    format!("{e:#}").into()
}

#[wasm_bindgen]
#[derive(Default)]
pub struct MotionMixer {
    settings: String,
    pictures: Vec<Picture>,
    luts: Luts,
    stack: Option<Composite>,
    shutter: Shutter,
    size: [u32; 2],
    display: Lighting,
    // ImageData borrows this storage until the host blits or copies the view.
    output: Vec<u8>,
}

impl MotionMixer {
    fn take_canvas(&mut self) -> Result<Frame, JsValue> {
        self.stack
            .take()
            .ok_or("Missing canvas")?
            .finish()
            .map_err(error)
    }

    fn finish_frame(&mut self) -> Result<Frame, JsValue> {
        if self.stack.is_some() {
            // Direct output also cancels an interrupted exposure.
            self.shutter = Shutter::default();
            self.take_canvas()
        } else {
            self.shutter.finish().map_err(error)
        }
    }

    fn submit(&mut self, index: usize, json: &str, source: Option<Pixels>) -> Result<()> {
        let Draw {
            info,
            local,
            source: time,
        } = serde_json::from_str(json)?;
        ensure!(
            time.is_finite() && local.is_finite(),
            "invalid frame number"
        );
        let pic = self.pictures.get_mut(index).context("missing clip")?;
        let size = self.size;
        let placement = &pic.placement;
        let full_canvas = matches!(&pic.generator,Some(Generator::Vector(v)) if v["type"]=="path");
        let fresh;
        let pix = match (source.as_ref(), &pic.generator) {
            (None, Some(generator)) => {
                // Static labels do not need reshaping or rasterization on each frame.
                if let Some((cached, pixels)) = &pic.label
                    && *cached == size
                {
                    pixels
                } else {
                    fresh = generator.draw(time, size, placement)?;
                    if matches!(generator,Generator::Text(t) if !t.animated())
                        && fresh.data.len() <= 131072
                    {
                        &pic.label.insert((size, fresh)).1
                    } else {
                        &fresh
                    }
                }
            }
            (Some(pix), None) => pix,
            _ => bail!("source and clip do not match"),
        };

        let stack = self.stack.as_mut().context("missing canvas")?;
        if placement.effects.is_empty()
            && (placement.pin.is_none() || full_canvas)
            && let Some((output, parent, opacity)) = stack.direct(&info)?
        {
            return pix.paint(
                output,
                placement,
                local,
                &[],
                Layer {
                    target: Target::Over(opacity),
                    parent,
                    full_canvas,
                },
            );
        }
        stack.push(&info, |backdrop, parent| {
            pix.frame(
                size,
                placement,
                local,
                &[],
                Layer {
                    target: Target::Isolated(backdrop),
                    parent,
                    full_canvas,
                },
            )
        })
    }
}
fn rgba(bytes: &[u8], width: usize) -> Result<Pixels> {
    let (samples, tail) = bytes.as_chunks::<4>();
    ensure!(
        tail.is_empty() && width != 0 && samples.len().is_multiple_of(width),
        "invalid RGBA frame"
    );
    let height = samples.len() / width;
    check_size(width, height)?;
    static SRGB: OnceLock<[f32; 256]> = OnceLock::new();
    let table = SRGB.get_or_init(|| std::array::from_fn(|i| crate::shading::srgb([i as u8; 3]).x));
    let data = samples
        .iter()
        .map(|&[r, g, b, a]| {
            let alpha = f32::from(a) / 255.;
            let color = Vec3::new(table[r as usize], table[g as usize], table[b as usize]);
            (color * alpha).extend(alpha)
        })
        .collect();
    Ok(Pixels {
        width,
        height,
        data,
    })
}

#[wasm_bindgen]
impl MotionMixer {
    #[wasm_bindgen(constructor)]
    pub fn new(settings: &str) -> Result<MotionMixer, JsValue> {
        let project: Project = serde_json::from_str(settings).map_err(error)?;
        let groups = Groups::build(project.groups, project.group_canvas).map_err(error)?;
        let spans = project
            .spans
            .into_iter()
            .map(|(a, b, t, n)| Ok((a, b, t, groups.owner(groups.id(n.as_deref())?))))
            .collect::<Result<Vec<_>>>()
            .map_err(error)?;
        groups::validate_order(&spans).map_err(error)?;
        Ok(Self {
            settings: settings.into(),
            ..Self::default()
        })
    }
    pub fn lut(&mut self, name: &str, bytes: &[u8]) -> Result<(), JsValue> {
        let luts = Rc::get_mut(&mut self.luts).ok_or("Load LUTs before adding layers.")?;
        if luts.len() >= 4 || bytes.len() > 12 << 20 {
            return Err("Use up to four LUTs of 12 MiB each.".into());
        }
        let lut =
            crate::post::Lut::parse(std::str::from_utf8(bytes).map_err(error)?).map_err(error)?;
        if !lut.valid_project_cube() {
            return Err("Invalid 3D LUT.".into());
        }
        luts.insert(name.into(), lut);
        Ok(())
    }
    pub fn add(&mut self, settings: &str, font: &[u8]) -> Result<usize, JsValue> {
        let spec = serde_json::from_str(settings).map_err(error)?;
        let pic = Picture::compile(spec, font, self.luts.clone()).map_err(error)?;
        let index = self.pictures.len();
        self.pictures.push(pic);
        Ok(index)
    }
    pub fn begin(
        &mut self,
        width: u32,
        height: u32,
        frame: f64,
        grade: &str,
    ) -> Result<(), JsValue> {
        self.stack = None;
        self.output.clear();
        let tone_map = match grade {
            "clip" => ToneMap::Clip,
            "agx" => ToneMap::AgX,
            _ => {
                self.shutter = Shutter::default();
                return Err("Unknown display transform.".into());
            }
        };
        let recycled = self
            .shutter
            .begin(self.size == [width, height] && self.display.tone_map == tone_map);
        let project: Project = serde_json::from_str(&self.settings).map_err(error)?;
        let groups = Groups::build(project.groups, project.group_canvas).map_err(error)?;
        self.display.tone_map = tone_map;
        self.display.exposure = 0.;
        self.size = [width, height];
        self.stack = Some(Composite::new(width, height, frame, groups, recycled).map_err(error)?);
        Ok(())
    }

    /// Consume the canvas as one weighted shutter tap. Use first=true to
    /// start an exposure, including after a cancelled or failed draw.
    pub fn accumulate(&mut self, first: bool, weight: f32) -> Result<(), JsValue> {
        if first {
            self.shutter = Shutter::default();
        }
        let tap = self.take_canvas()?;
        self.shutter.accumulate(tap, first, weight).map_err(error)
    }

    /// Resolve the normalized exposure. Call finish() or finish_linear()
    /// next, without beginning another canvas.
    pub fn resolve(&mut self) -> Result<(), JsValue> {
        if self.stack.is_some() {
            return Err("Accumulate the current canvas before resolving.".into());
        }
        self.shutter.resolve().map_err(error)
    }
    pub fn generate(&mut self, index: usize, json: &str) -> Result<(), JsValue> {
        self.submit(index, json, None).map_err(error)
    }
    pub fn plate(
        &mut self,
        index: usize,
        json: &str,
        bytes: &[u8],
        width: usize,
    ) -> Result<(), JsValue> {
        self.submit(index, json, Some(rgba(bytes, width).map_err(error)?))
            .map_err(error)
    }
    pub fn linear_plate(
        &mut self,
        index: usize,
        json: &str,
        image: &LinearPlate,
    ) -> Result<(), JsValue> {
        let (width, pixels) = image.pixels();
        let data = pixels.iter().copied().map(Vec4::from_array).collect();
        self.submit(
            index,
            json,
            Some(Pixels {
                width,
                height: pixels.len() / width,
                data,
            }),
        )
        .map_err(error)
    }
    pub fn render(
        &mut self,
        player: &mut Player,
        transparent: bool,
        json: &str,
    ) -> Result<(), JsValue> {
        let info = serde_json::from_str(json).map_err(error)?;
        self.stack
            .as_mut()
            .ok_or("Missing canvas")?
            .push(&info, |backdrop, _| {
                player.composite_frame(backdrop.width(), backdrop.height(), transparent)
            })
            .map_err(error)
    }
    pub fn capture(&mut self, bytes: &[u8], json: &str) -> Result<(), JsValue> {
        let info = serde_json::from_str(json).map_err(error)?;
        let [w, h] = self.size;
        if bytes.len() != w as usize * h as usize * 4 {
            return Err("Invalid captured frame".into());
        }
        self.stack
            .as_mut()
            .ok_or("Missing canvas")?
            .push(&info, |_, _| {
                let mut frame = Frame::new(w, h)?;
                frame.enable_linear();
                let planes = frame.planes_mut();
                planes.rgba.copy_from_slice(bytes);
                for (c, p) in planes
                    .linear
                    .unwrap()
                    .iter_mut()
                    .zip(bytes.as_chunks::<4>().0)
                {
                    *c = crate::shading::srgb([p[0], p[1], p[2]]);
                }
                Ok(frame)
            })
            .map_err(error)
    }
    /// Complete a nested composition before display grading or flattening.
    /// Reuse the returned plate with linear_plate(), then call its free().
    /// The mixer can begin the next frame independently.
    pub fn finish_linear(&mut self) -> Result<LinearPlate, JsValue> {
        LinearPlate::from_frame(self.finish_frame()?)
    }

    pub fn png(&self) -> Result<Vec<u8>, JsValue> {
        crate::browser::bindings::still_png(self.size[0], self.size[1], &self.output)
    }

    pub fn finish(&mut self, flatten: bool) -> Result<ImageData, JsValue> {
        let mut frame = self.finish_frame()?;
        let planes = frame.planes_mut();
        for (&rgb, p) in planes
            .linear
            .unwrap()
            .iter()
            .zip(planes.rgba.as_chunks_mut::<4>().0)
        {
            let alpha = p[3];
            *p = self.display.rgba(rgb);
            if flatten {
                for c in &mut p[..3] {
                    *c = (f32::from(*c) * f32::from(alpha) / 255.).round() as u8;
                }
            } else {
                p[3] = alpha;
            }
        }
        self.output = frame.rgba;
        ImageData::new_with_u8_clamped_array_and_sh(
            Clamped(&self.output),
            self.size[0],
            self.size[1],
        )
    }
}

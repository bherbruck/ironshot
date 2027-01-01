//! Shared plate placement, generated media and scene-linear clip effects.
mod effects;
pub(crate) mod generator;
pub(crate) mod groups;
pub(crate) mod pin;
pub(crate) mod ramp;
mod text;
mod tracked;
pub(crate) mod transform;
pub(crate) use text::TextPlate;
pub(crate) use transform::{FitAlign, Transform};

#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(not(target_arch = "wasm32"))]
mod child;
#[cfg(not(target_arch = "wasm32"))]
mod host;
#[cfg(not(target_arch = "wasm32"))]
mod matte;
#[cfg(not(target_arch = "wasm32"))]
mod relight;
#[cfg(not(target_arch = "wasm32"))]
pub(super) mod studio;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod timing;
#[cfg(not(target_arch = "wasm32"))]
mod video;
use anyhow::{Result, ensure};
#[cfg(not(target_arch = "wasm32"))]
use host::{check_file, extension};
use ironshot::{
    Frame,
    glam::{Affine2, Vec2, Vec3, Vec4, vec2},
};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use serde::Deserialize;
use std::rc::Rc;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use {
    child::{Child, Children, Clock},
    host::{Plate, Settings, custom_font, load_luts},
    matte::Selection,
    relight::Adjustments,
};

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Fit {
    #[default]
    Contain,
    Cover,
    Stretch,
}

pub(super) type Luts = Rc<std::collections::BTreeMap<String, ironshot::post::Lut>>;
pub(super) enum Generator {
    Text(Box<TextPlate>),
    Vector(serde_json::Value),
}
impl Generator {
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

#[derive(Clone, Copy)]
enum Target<'a> {
    Isolated(&'a Frame),
    #[cfg(target_arch = "wasm32")]
    Over(f32),
}
struct Layer<'a> {
    target: Target<'a>,
    parent: Affine2,
    full_canvas: bool,
}
struct Placement {
    pin: Option<Box<tracked::Pin>>,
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
        self.paint(&mut frame, placement, local_frame, gains, layer)?;
        Ok(frame)
    }

    fn paint(
        &self,
        frame: &mut Frame,
        placement: &Placement,
        local_frame: f64,
        gains: &[(&Pixels, Vec3)],
        layer: Layer<'_>,
    ) -> Result<()> {
        let (w, h) = (frame.width(), frame.height());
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
        let pin = if let Some(binding) = &placement.pin {
            let Some(sample) = binding.at(local_frame, corner, area)? else {
                return Ok(());
            };
            Some(sample)
        } else {
            None
        };
        // A generated path already contains the full premultiplied canvas.
        // For a lone tracking warp, read it directly. This skips the copy
        // through a second canvas and the intervening 8-bit alpha rounding.
        let direct = layer.full_canvas && placement.effects.is_empty();
        let mapped = pin.as_ref().filter(|_| direct);
        let has_effects = !placement.effects.is_empty() || (pin.is_some() && !direct);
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
        // Skip rows outside unrotated labels, while retaining the original
        // per-pixel crop for fractional edges. Paths may extend outside the rect.
        let [start, end] = if let Some(map) = mapped
            && lookup == Affine2::IDENTITY
        {
            map.rows(pixels.y, [w, h])
        } else if crop && !layer.full_canvas && lookup == Affine2::IDENTITY {
            [corner.y.floor() - 1., (corner.y + area.y).ceil() + 1.]
                .map(|y| y.clamp(0., h as f32) as usize * w as usize)
        } else {
            [0, w as usize * h as usize]
        };
        let planes = frame.planes_mut();
        // Timeline grades once after blending. It only consumes linear RGB
        // and the alpha byte, so the intermediate RGB bytes need no encoding.
        effects::pixels::write(&mut planes.linear.unwrap()[start..end])
            .zip(effects::pixels::rows(
                &mut planes.rgba[start * 4..end * 4],
                4,
            ))
            .enumerate()
            .for_each(|(i, (rgb, rgba))| {
                let i = i + start;
                let at = |image: &Pixels| {
                    if let Some(map) = mapped {
                        let p = vec2((i % w as usize) as f32 + 0.5, (i / w as usize) as f32 + 0.5);
                        return map.color(lookup.transform_point2(p * pixels), |q| {
                            image.sample(q / out)
                        });
                    }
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
                    let color = (color / sample.w) * gain;
                    let alpha = (sample.w * coverage * 255.).round() as u8;
                    match layer.target {
                        Target::Isolated(_) => {
                            *rgb = color;
                            rgba[3] = alpha;
                        }
                        #[cfg(target_arch = "wasm32")]
                        Target::Over(weight) => {
                            let a = weight * (f32::from(alpha) / 255.);
                            if a == 1. {
                                *rgb = color;
                                rgba[3] = 255;
                            } else if a > 0. {
                                let kept = (f32::from(rgba[3]) / 255.) * (1. - a);
                                let total = kept + a;
                                rgba[3] = (total * 255.).round() as u8;
                                *rgb = if rgba[3] == 0 {
                                    Vec3::ZERO
                                } else {
                                    (*rgb * kept + color * a) / total
                                };
                            }
                        }
                    }
                }
            });
        if has_effects {
            effects::apply(
                frame,
                &placement.effects,
                pin,
                local_frame,
                [origin.x, origin.y, extent.x, extent.y],
                authored,
                inverse,
                opacity,
                &placement.luts,
                match layer.target {
                    Target::Isolated(backdrop) => Some(backdrop),
                    #[cfg(target_arch = "wasm32")]
                    Target::Over(_) => None,
                },
            )?;
        }
        Ok(())
    }
}

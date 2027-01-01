//! Ordered Bloodshot v1 clip effects. Compile every control before touching
//! the frame, including keys outside the current shutter interval.
mod color;
mod field;
mod geometry;
mod light_wrap;
mod lut;
mod params;
pub(super) mod pixels;
mod spatial;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use ironshot::{
    Frame,
    glam::{Affine2, Vec2, Vec3, Vec4, vec2, vec3},
    post::Lut,
};
use params::Params;
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use serde_json::Value;
use std::collections::BTreeMap;

const Y: Vec3 = vec3(0.2126, 0.7152, 0.0722);
const PX: f32 = 65536.;
type Op = Box<dyn FnOnce(&mut Image)>;
type Luts = BTreeMap<String, Lut>;

enum Effect {
    Local(Op),
    Wrap(light_wrap::Wrap),
}

fn stack(values: &[Value], time: f64, luts: &Luts) -> Result<Vec<Effect>> {
    ensure!(values.len() <= 16, "at most 16 effects per clip");
    values
        .iter()
        .enumerate()
        .map(|(i, v)| effect(v, time, luts).with_context(|| format!("effects[{i}]")))
        .collect()
}

fn effect(v: &Value, time: f64, luts: &Luts) -> Result<Effect> {
    let mut args = Params::new(v, time)?;
    let kind = args
        .get("type")
        .and_then(Value::as_str)
        .context("missing effect type")?;
    let operation = if kind == "light_wrap" {
        Effect::Wrap(light_wrap::Wrap::parse(&mut args)?)
    } else {
        Effect::Local(match kind {
            "lut" => lut::compile(&mut args, luts)?,
            "invert" | "grade" | "chroma_key" | "luma_key" | "hsl_secondary" => {
                color::compile(kind, &mut args)?
            }
            "mask" | "frame" | "corner_pin" => geometry::compile(kind, &mut args)?,
            "film_grain" | "fractal_noise" | "turbulent_displace" => {
                field::compile(kind, &mut args)?
            }
            "blur" | "directional_blur" | "drop_shadow" | "matte_cleanup" | "glow" => {
                spatial::compile(kind, &mut args)?
            }
            _ => bail!("unsupported Bloodshot effect {kind:?}"),
        })
    };
    args.finish()?;
    Ok(operation)
}

pub(crate) fn validate(effects: &[Value], duration: u32, luts: &Luts) -> Result<()> {
    ensure!(duration > 0, "empty clip duration");
    stack(effects, 0., luts)?;
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "the host supplies the pose and the resources for this output frame"
)]
pub(crate) fn apply(
    frame: &mut Frame,
    effects: &[Value],
    pin: Option<super::tracked::Sample>,
    local_frame: f64,
    fitted: [f32; 4],
    authored: [u32; 2],
    inverse: Affine2,
    opacity: f32,
    luts: &Luts,
    backdrop: Option<&Frame>,
) -> Result<()> {
    if effects.is_empty() && pin.is_none() {
        return Ok(());
    }
    ensure!(
        local_frame.is_finite() && !authored.contains(&0),
        "invalid effect time or canvas"
    );
    let mut ops = stack(effects, local_frame, luts)?;
    if let Some(pin) = pin {
        ops.insert(
            pin.after,
            Effect::Local(Box::new(move |image| {
                image.filter(|source, pixel, _| {
                    pin.color(pixel / source.scale, |at| source.sample(at, true))
                });
            })),
        );
    }
    let w = frame.width() as usize;
    let h = frame.height() as usize;
    let planes = frame.planes_mut();
    let rgb = planes
        .linear
        .context("clip effects require a linear frame")?;
    let alpha = planes.rgba.as_chunks_mut::<4>().0;
    let mut image = Image {
        w,
        h,
        scale: vec2(w as f32 / authored[0] as f32, h as f32 / authored[1] as f32),
        fitted: Vec4::from_array(fitted),
        data: pixels::read(rgb)
            .zip(pixels::read(alpha))
            .map(|(&c, p)| premul(c, p[3] as f32 / 255.))
            .collect(),
    };
    for op in ops {
        match op {
            Effect::Local(run) => run(&mut image),
            Effect::Wrap(wrap) => wrap.apply(&mut image, inverse, backdrop)?,
        }
    }
    pixels::write(rgb)
        .zip(pixels::write(alpha))
        .enumerate()
        .for_each(|(i, (c, p))| {
            // Transform the finished layer, so masks, frames and shadows
            // move with the source. Filter coverage and premultiplied RGB together.
            let v = if inverse == Affine2::IDENTITY {
                image.data[i]
            } else {
                let q = vec2((i % w) as f32, (i / w) as f32) + 0.5;
                let uv = inverse.transform_point2(q / image.scale) * image.scale;
                if uv.cmplt(Vec2::splat(-0.5)).any()
                    || uv.cmpgt(vec2(w as f32, h as f32) + 0.5).any()
                {
                    Vec4::ZERO
                } else {
                    image.sample(uv, true)
                }
            };
            p[3] = ((v.w * opacity).clamp(0., 1.) * 255.).round() as u8;
            *c = if p[3] == 0 { Vec3::ZERO } else { straight(v) };
        });
    Ok(())
}

fn smooth(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}
fn premul(rgb: Vec3, a: f32) -> Vec4 {
    (rgb * a).extend(a)
}
fn straight(c: Vec4) -> Vec3 {
    if c.w > 0. {
        c.truncate() / c.w
    } else {
        Vec3::ZERO
    }
}
fn point(f: impl Fn(Vec4) -> Vec4 + Send + Sync + 'static) -> Op {
    Box::new(move |im| pixels::write(&mut im.data).for_each(|v| *v = f(*v)))
}

// Keep subpixel coverage and premultiplied, linear color in f32 throughout
// the stack. All continuous coordinates are measured from the top left edge.
struct Image {
    w: usize,
    h: usize,
    scale: Vec2,
    fitted: Vec4,
    data: Vec<Vec4>,
}
impl Image {
    fn unit(&self) -> f32 {
        (self.scale.x * self.scale.y).sqrt()
    }
    fn map(&mut self, f: impl Fn(Vec2, Vec4) -> Vec4 + Send + Sync) {
        let w = self.w;
        pixels::write(&mut self.data)
            .enumerate()
            .for_each(|(i, c)| {
                let p = vec2((i % w) as f32, (i / w) as f32) + 0.5;
                *c = f(p, *c);
            });
    }
    fn filter(&mut self, f: impl Fn(&Image, Vec2, Vec4) -> Vec4 + Send + Sync) {
        let next = pixels::read(&self.data)
            .enumerate()
            .map(|(i, &c)| {
                let p = vec2((i % self.w) as f32, (i / self.w) as f32) + 0.5;
                f(self, p, c)
            })
            .collect();
        self.data = next;
    }
    fn at(&self, x: i32, y: i32, clear: bool) -> Vec4 {
        let u = x.clamp(0, self.w as i32 - 1);
        let v = y.clamp(0, self.h as i32 - 1);
        if clear && (x != u || y != v) {
            Vec4::ZERO
        } else {
            self.data[v as usize * self.w + u as usize]
        }
    }
    fn sample(&self, p: Vec2, clear: bool) -> Vec4 {
        let q = p - 0.5;
        let base = q.floor();
        let f = q - base;
        let x = (base.x as i32).min(i32::MAX - 1);
        let y = (base.y as i32).min(i32::MAX - 1);
        let line = |row| self.at(x, row, clear).lerp(self.at(x + 1, row, clear), f.x);
        line(y).lerp(line(y + 1), f.y)
    }
}

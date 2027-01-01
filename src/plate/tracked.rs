//! Render tracked layers in their authored canvas, before the group pose.
use super::pin::{Binding, Print, Warp};
use anyhow::{Context, Result, ensure};
use ironshot::glam::{Vec2, Vec3, Vec4};
use serde_json::Value;

pub(super) struct Pin {
    print: Option<Print>,
    binding: Binding,
    after: usize,
    cloth: Vec3,
}

pub(super) fn compile(
    spec: Option<&Value>,
    length: u32,
    canvas: Option<[u32; 2]>,
    effects: usize,
) -> Result<Option<Box<Pin>>> {
    let Some(spec) = spec else { return Ok(None) };
    let after = match spec.get("after_effects") {
        None => effects,
        Some(n) => usize::try_from(n.as_u64().context("invalid pin.after_effects")?)?,
    };
    ensure!(
        after <= effects && effects < 16,
        "pin must fit in a 16-effect stack"
    );
    let binding = Binding::new(spec, length, canvas.context("pin requires plate_canvas")?)?;
    let setting = |key: &str, default: f32| -> Result<f32> {
        let Some(v) = spec["cloth"].get(key) else {
            return Ok(default);
        };
        let value = v.as_f64().context("expected numeric cloth setting")?;
        ensure!((0.0..=1.0).contains(&value), "pin.cloth.{key} outside 0..1");
        Ok(value as f32)
    };
    let cloth = Vec3::new(
        setting("shading", 1.)?,
        setting("sheen", 0.)?,
        setting("occlusion", setting("deformation", 1.)?)?,
    );
    Ok(Some(Box::new(Pin {
        print: Print::new(spec),
        binding,
        after,
        cloth,
    })))
}

pub(super) struct Sample {
    print: Option<Print>,
    pub after: usize,
    warp: Warp,
    min: Vec2,
    max: Vec2,
    corner: Vec2,
    size: Vec2,
    cloth: Vec3,
}
impl Pin {
    pub fn at(&self, frame: f64, corner: Vec2, size: Vec2) -> Result<Option<Sample>> {
        let Some(warp) = self.binding.warp(frame)? else {
            return Ok(None);
        };
        let [min, max] = warp.bounds();
        Ok(Some(Sample {
            print: self.print.map(|p| p.with_size(size)),
            after: self.after,
            warp,
            min,
            max,
            corner,
            size,
            cloth: self.cloth,
        }))
    }
}
impl Sample {
    pub fn rows(&self, pixel_height: f32, [w, h]: [u32; 2]) -> [usize; 2] {
        [
            (self.min.y / pixel_height).floor(),
            (self.max.y / pixel_height).ceil(),
        ]
        .map(|row| row.clamp(0., h as f32) as usize * w as usize)
    }

    /// Sample an already cropped, premultiplied layer. Clamp to the outer
    /// texel centers so the crop's transparent neighbors cannot bleed in.
    pub fn color(&self, point: Vec2, read: impl Fn(Vec2) -> Vec4) -> Vec4 {
        if point.cmplt(self.min).any() || point.cmpgt(self.max).any() {
            return Vec4::ZERO;
        }
        let Some((uv, detail)) = self.warp.resolve(point) else {
            return Vec4::ZERO;
        };
        let inset = (self.size * 0.5).min(Vec2::splat(0.5));
        let sample =
            |tex: Vec2| read(self.corner + (tex * self.size).clamp(inset, self.size - inset));
        let ink = sample(uv);
        if let (Warp::Surface(map), Some(print)) = (&self.warp, &self.print) {
            return map.print(point, uv, ink, print, sample);
        }
        let gain = 1. + self.cloth.x * (detail.x - 1.);
        let rgb = ink.truncate() * gain + Vec3::splat(ink.w * self.cloth.y * detail.y);
        let coverage = 1. + self.cloth.z * (detail.z - 1.);
        rgb.extend(ink.w) * coverage.clamp(0., 1.)
    }
}

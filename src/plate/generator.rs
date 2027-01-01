//! Bloodshot v1 generated media in premultiplied linear light.
mod path;
mod stroke;
use super::{Pixels, check_size, effects::pixels, transform::Curve};
use anyhow::{Context, Result, bail, ensure};
use ironshot::{
    glam::{Vec2, Vec4, vec2},
    shading::srgb,
};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use serde_json::Value;

fn fields(v: &Value, allowed: &[&str]) -> Result<()> {
    for key in v.as_object().context("expected a generator object")?.keys() {
        ensure!(
            allowed.contains(&key.as_str()),
            "unknown generator field {key:?}"
        );
    }
    Ok(())
}

fn number(v: &Value, key: &str, default: f64, min: f64, max: f64) -> Result<f64> {
    let Some(x) = v.get(key) else {
        return Ok(default);
    };
    x.as_f64()
        .filter(|x| (min..=max).contains(x))
        .with_context(|| format!("{key} must be in {min}..={max}"))
}

fn color(v: &Value, key: &str, default: Option<Vec4>) -> Result<Vec4> {
    let Some(raw) = v.get(key) else {
        return default.with_context(|| format!("missing {key}"));
    };
    let hex = raw
        .as_str()
        .and_then(|s| s.strip_prefix('#'))
        .filter(|s| matches!(s.len(), 6 | 8) && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .with_context(|| format!("{key} must be #RRGGBB or #RRGGBBAA"))?;
    let word = u32::from_str_radix(hex, 16)?;
    let [r, g, b, a] = if hex.len() == 6 {
        word << 8 | 255
    } else {
        word
    }
    .to_be_bytes();
    Ok(srgb([r, g, b]).extend(1.) * (a as f32 / 255.))
}

enum Generator {
    Solid { ink: Vec4, radius: f32 },
    Gradient { start: Vec4, end: Vec4, angle: f64 },
    Path(path::Path),
}

fn parse(v: &Value) -> Result<Generator> {
    let alpha = number(v, "alpha", 1., 0., 1.)? as f32;
    Ok(
        match v
            .get("type")
            .and_then(Value::as_str)
            .context("missing generator type")?
        {
            "solid" => {
                fields(v, &["type", "color", "alpha", "radius"])?;
                Generator::Solid {
                    ink: color(v, "color", Some(Vec4::ONE))? * alpha,
                    radius: number(v, "radius", 0., 0., 7680.)? as f32,
                }
            }
            "gradient" => {
                fields(v, &["type", "from", "to", "angle", "alpha"])?;
                Generator::Gradient {
                    start: color(v, "from", None)? * alpha,
                    end: color(v, "to", None)? * alpha,
                    angle: number(v, "angle", 0., -360000., 360000.)?.rem_euclid(360.),
                }
            }
            "path" => Generator::Path(path::Path::parse(v)?),
            kind => bail!("unsupported generator {kind:?}"),
        },
    )
}

pub(crate) fn validate(media: &Value) -> Result<()> {
    parse(media).map(drop)
}

struct Surface {
    rect: Vec2,
    origin: Vec2,
    scale: Vec2,
    pixels: Pixels,
}

impl Surface {
    fn shade(&mut self, sample: impl Fn(Vec2) -> Vec4 + Send + Sync) {
        let w = self.pixels.width;
        let origin = self.origin;
        let extent = self.rect * self.scale;
        pixels::write(&mut self.pixels.data)
            .enumerate()
            .for_each(|(i, p)| {
                let q = vec2((i % w) as f32 + 0.5, (i / w) as f32 + 0.5) - origin;
                if q.cmpge(Vec2::ZERO).all() && q.cmplt(extent).all() {
                    *p = sample(q / extent);
                }
            });
    }

    fn solid(&mut self, ink: Vec4, radius: f32) {
        let half = self.rect * 0.5;
        let r = radius.min(half.min_element());
        let scale = self.scale.min_element();
        self.shade(|uv| {
            let p = ((uv * 2. - Vec2::ONE).abs() - Vec2::ONE) * half + Vec2::splat(r);
            if r == 0. || p.min_element() <= 0. {
                ink
            } else {
                ink * ((r - p.length()) * scale + 0.5).clamp(0., 1.)
            }
        });
    }

    fn gradient(&mut self, start: Vec4, end: Vec4, angle: f64) {
        // Project the four corners onto the physical gradient direction.
        let dir = match angle {
            0. => Vec2::X,
            90. => Vec2::Y,
            180. => -Vec2::X,
            270. => -Vec2::Y,
            _ => {
                let (s, c) = angle.to_radians().sin_cos();
                vec2(c as f32, s as f32)
            }
        };
        let v = dir * self.rect;
        let weights = v / v.abs().element_sum();
        self.shade(|uv| {
            let t = 0.5 + (uv - Vec2::splat(0.5)).dot(weights);
            start.lerp(end, t.clamp(0., 1.))
        });
    }
}

pub(super) fn render(
    media: &Value,
    source_frame: f64,
    extent: Vec2,
    canvas_scale: Vec2,
) -> Result<Pixels> {
    let dimensions = extent.round().max(Vec2::ONE);
    let scale = canvas_scale * (dimensions / extent);
    render_canvas(
        media,
        source_frame,
        dimensions,
        scale,
        Vec2::ZERO,
        dimensions.as_uvec2().to_array(),
    )
}

pub(super) fn render_canvas(
    media: &Value,
    frame: f64,
    extent: Vec2,
    scale: Vec2,
    origin: Vec2,
    [w, h]: [u32; 2],
) -> Result<Pixels> {
    let rect = extent / scale;
    ensure!(
        frame.is_finite()
            && rect.is_finite()
            && rect.min_element() > 0.
            && scale.is_finite()
            && scale.min_element() > 0.
            && origin.is_finite(),
        "invalid generator time or geometry"
    );
    let (width, height) = (w as usize, h as usize);
    check_size(width, height)?;
    let generator = parse(media)?;
    let mut surface = Surface {
        rect,
        origin,
        scale,
        pixels: Pixels {
            width,
            height,
            data: vec![Vec4::ZERO; width * height],
        },
    };
    match generator {
        Generator::Solid { ink, radius } => surface.solid(ink, radius),
        Generator::Gradient { start, end, angle } => surface.gradient(start, end, angle),
        Generator::Path(p) => p.draw(&mut surface, frame)?,
    }
    Ok(surface.pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn diagonal_ramp_respects_physical_aspect_and_discards_transparent_rgb() {
        let media =
            json!({"type":"gradient","from":"#ff000000","to":"#0000ff","angle":45,"alpha":0.5});
        let image = render(&media, 0., vec2(64., 32.), Vec2::ONE).unwrap();
        for (i, &p) in image.data.iter().enumerate() {
            let t = ((i % 64 + i / 64 + 1) as f32) / 96.;
            assert!(
                (p - Vec4::new(0., 0., 0.5 * t, 0.5 * t))
                    .abs()
                    .max_element()
                    < 2e-7
            );
        }
        let reverse = json!({"type":"gradient","from":"#ffffff","to":"#000000","angle":-90});
        let image = render(&reverse, 0., vec2(8., 4.), Vec2::ONE).unwrap();
        assert_eq!(image.data[0].x, 0.125);
        assert_eq!(image.data[31].x, 0.875);
    }

    #[test]
    fn fractional_morph_and_trim_are_seekable_across_contours() {
        let source = json!({"type":"path","viewbox":[64,32],"stroke":"#ffffff","stroke_width":4,
            "commands":[
                {"at":0,"value":[["M",0,4],["L",64,4],["M",0,20],["C",8,20,24,20,64,20]]},
                {"at":1,"value":[["M",0,12],["L",64,12],["M",0,28],["C",8,28,24,28,64,28]]}
            ],"trim_start":[{"at":0,"value":100},{"at":1,"value":50}],"trim_end":25});
        let sample = |frame| {
            render(&source, frame, vec2(64., 32.), Vec2::ONE)
                .unwrap()
                .data
        };
        let pixels = sample(0.5);
        for (x, y, coverage) in [
            (8, 8, 0.),
            (48, 8, 1.),
            (8, 24, 1.),
            (48, 24, 0.),
            (32, 16, 0.),
        ] {
            assert_eq!(pixels[64 * y + x].w, coverage);
        }
        assert_ne!(pixels, sample(0.));
        assert_eq!(pixels, sample(0.5));
    }

    #[test]
    fn stroke_bleeds_outside_the_fitted_box_and_overlaps_have_one_alpha() {
        let source = json!({"type":"path","viewbox":[32,32],"stroke":"#ffffff80","stroke_width":6,
            "commands":[["M",0,2],["L",0,30],["M",0,16],["L",28,16]]});
        let p = render_canvas(
            &source,
            0.,
            Vec2::splat(32.),
            Vec2::ONE,
            vec2(16., 0.),
            [64, 32],
        )
        .unwrap();
        assert_eq!(p.data[16 * 64 + 14].w, 128. / 255.);
        assert_eq!(p.data[16 * 64 + 16].w, 128. / 255.);
        assert_eq!(p.data[16 * 64 + 12].w, 0.);
    }

    #[test]
    fn checks_every_key_and_rejects_midpoint_collapse_even_with_convex_endpoints() {
        let polygon = json!([
            ["M", 0, 0],
            ["L", 20, 0],
            ["L", 20, 20],
            ["L", 0, 20],
            ["Z"]
        ]);
        let mut source = json!({"type":"path","viewbox":[32,32],"fill":"#123abc","commands":[
            {"at":-2,"value":polygon},{"at":9000,"value":polygon}]});
        validate(&source).unwrap();
        for end in [
            json!([
                ["M", 20, 20],
                ["L", 0, 20],
                ["L", 0, 0],
                ["L", 20, 0],
                ["Z"]
            ]),
            json!([["M", 0, 0], ["L", 20, 0], ["L", 20, 20], ["Z"]]),
            json!([["M", 0, 0], ["L", 20, 0], ["L", 20, 20], ["L", 0, 20]]),
        ] {
            source["commands"][1]["value"] = end;
            assert!(validate(&source).is_err());
        }
        for bad in [
            json!({"type":"gradient","from":"#fff","to":"#123456"}),
            json!({"type":"gradient","from":"#ffffff","to":"#123456","angle":360001}),
            json!({"type":"solid","radius":-1}),
            json!({"type":"path","fill":"#ffffff","stroke":"#ffffff80","stroke_width":1,"viewbox":[32,32],"commands":polygon}),
            json!({"type":"path","fill":"#ffffff","trim_start":10,"viewbox":[32,32],"commands":polygon}),
            json!({"type":"path","stroke":"#ffffff","stroke_width":2,"trim_end":[{"at":0,"value":50},{"at":4,"value":101}],"viewbox":[32,32],"commands":polygon}),
        ] {
            assert!(validate(&bad).is_err(), "{bad}");
        }
    }
}

use super::*;
use ironshot::glam::{DMat3, Vec4Swizzles};

pub(super) fn compile(kind: &str, p: &mut Params<'_>) -> Result<Op> {
    match kind {
        "mask" => mask(p),
        "frame" => frame(p),
        _ => pin(p),
    }
}

fn rounded(q: Vec2, h: Vec2, r: f32) -> f32 {
    let d = q.abs() - h + r;
    d.max(Vec2::ZERO).length() + d.max_element().min(0.) - r
}

// Minimize distance to the ellipse in the first quadrant. The scaled
// circle gives a lower bound, so most pixels need no iterative solve.
fn ellipse(mut q: Vec2, mut h: Vec2, reach: f32) -> f32 {
    if h.x == h.y {
        return q.length() - h.x;
    }
    if h.x < h.y {
        std::mem::swap(&mut h.x, &mut h.y);
        std::mem::swap(&mut q.x, &mut q.y);
    }
    let bound = vec2(q.x * h.y / h.x, q.y).length() - h.y;
    if bound.abs() > reach {
        return bound;
    }
    let mut l = 0.;
    let mut r = 1.;
    for _ in 0..22 {
        let t = (l + r) * 0.5;
        let point = vec2(1. - t * t, 2. * t) / (1. + t * t);
        if (h * point - q).dot(h * point.perp()) < 0. {
            l = t
        } else {
            r = t
        }
    }
    let nearest = h * vec2(1. - r * r, 2. * r) / (1. + r * r);
    nearest.distance(q).copysign(bound)
}

fn mask(p: &mut Params<'_>) -> Result<Op> {
    let rect = p.choice("shape", "ellipse", "rounded_box")?;
    let center = vec2(
        p.number("center_x", -PX, PX, f32::NAN)?,
        p.number("center_y", -PX, PX, f32::NAN)?,
    );
    let h = vec2(
        p.number("half_width", 0., PX, f32::NAN)?,
        p.number("half_height", 0., PX, f32::NAN)?,
    );
    ensure!(
        center.is_finite() && h.is_finite(),
        "mask requires center_x, center_y, half_width and half_height"
    );
    let angle = p.number("angle", -360000., 360000., 0.)?;
    let axis = Vec2::from_angle((angle % 360.).to_radians());
    let radius = p.number("radius", 0., PX, 0.)?.min(h.min_element());
    let expand = p.number("expansion", -PX, PX, 0.)?;
    let inner = p.number("feather", 0., PX, 0.)?;
    let outer = p.number("outer_feather", 0., PX, inner)?;
    let invert = p.toggle("invert", false)?;
    let opacity = p.unit("opacity", 1.)?;
    Ok(Box::new(move |im| {
        let scale = im.scale;
        let aa = 0.5 / im.unit();
        let reach = expand.abs() + inner.max(outer).max(aa);
        im.map(|q, c| {
            let delta = q / scale - center;
            let v = vec2(delta.dot(axis), delta.dot(axis.perp())).abs();
            let mut coverage = 0.;
            if h.min_element() > 0. {
                let d = if rect {
                    rounded(v, h, radius)
                } else {
                    ellipse(v, h, reach)
                } - expand;
                let feather = if d < 0. { inner } else { outer };
                coverage = smooth(0.5 - 0.5 * d / feather.max(aa));
            }
            if invert {
                coverage = 1. - coverage;
            }
            c * (coverage * opacity)
        });
    }))
}

fn rect(p: &mut Params<'_>, name: &'static str) -> Result<Option<Vec4>> {
    let Some(v) = p.get(name) else {
        return Ok(None);
    };
    let r = Vec4::from_array(params::array(v, -PX, PX)?);
    ensure!(
        (r.xy() + r.zw()).cmpgt(r.xy()).all(),
        "{name} needs positive width and height"
    );
    Ok(Some(r))
}

// Clip each pixel footprint to the box first. Only pixels crossing a round
// corner need the remaining integral of the quarter-circle's visible span.
fn frame_coverage(v: Vec2, h: Vec2, radius: f32, scale: Vec2) -> f32 {
    let half = 0.5 / scale;
    let lo = (v - half).max(-h);
    let hi = (v + half).min(h);
    let size = hi - lo;
    if size.min_element() <= 0. {
        return 0.;
    }
    let area = size * scale;
    let full = (area.x * area.y).min(1.);
    let center = h - radius;
    if radius <= 0. || (v.abs() + half - center).min_element() <= 0. {
        return full;
    }
    let d = rounded(v, h, radius);
    if d.abs() > half.length() {
        return if d > 0. { 0. } else { full };
    }
    let dy = size.y / 16.;
    let sum = (0..16)
        .map(|i| {
            let y = ((lo.y + (i as f32 + 0.5) * dy).abs() - center.y).max(0.);
            let x = center.x + (radius * radius - y * y).max(0.).sqrt();
            (hi.x.min(x) - lo.x.max(-x)).max(0.)
        })
        .sum::<f32>();
    (sum * dy * scale.x * scale.y).min(full)
}

fn frame(p: &mut Params<'_>) -> Result<Op> {
    let box_rect = rect(p, "rect")?;
    let radius = p.number("radius", 0., PX, 0.)?;
    let width = p.number("border_width", 0., PX, 0.)?;
    let border = p.rgba("border", Vec4::ONE)?;
    let alpha = p.unit("shadow_alpha", 0.)?;
    let offset = vec2(
        p.number("shadow_dx", -PX, PX, 0.)?,
        p.number("shadow_dy", -PX, PX, 0.)?,
    );
    let softness = p.number("shadow_softness", 0., 512., 0.)?;
    Ok(Box::new(move |im| {
        let scale = im.scale;
        let r = box_rect.unwrap_or(im.fitted / Vec4::new(scale.x, scale.y, scale.x, scale.y));
        let h = r.zw() * 0.5;
        let center = r.xy() + h;
        let radius = radius.min(h.min_element());
        let unit = im.unit();
        let coverage = |v, inset: f32| {
            if inset >= h.min_element() {
                0.
            } else {
                frame_coverage(v, h - inset, (radius - inset).max(0.), scale)
            }
        };
        im.map(|q, c| {
            let v = q / scale - center;
            let outer = coverage(v, 0.);
            let ring = if width > 0. {
                (outer - coverage(v, width)).max(0.) * border.w
            } else {
                0.
            };
            let mut out = c * (outer - ring) + border.truncate().extend(1.) * ring;
            if alpha > 0. {
                let d = rounded(v - offset, h, radius);
                let soft = smooth(0.5 - 0.5 * d / softness.max(unit.recip()));
                let a = coverage(v - offset, 0.);
                out.w += (1. - out.w) * alpha * (a + (soft - a) * (softness * unit).min(1.));
            }
            out
        });
    }))
}

fn pin(p: &mut Params<'_>) -> Result<Op> {
    let source = rect(p, "src")?;
    let corners = p
        .get("corners")
        .and_then(Value::as_array)
        .filter(|x| x.len() == 4)
        .context("corner_pin requires four corners")?;
    let mut pts = [Vec2::ZERO; 4];
    for (to, item) in pts.iter_mut().zip(corners) {
        *to = Vec2::from_array(params::array(item, -PX, PX)?);
    }
    let pts = pts.map(Vec2::as_dvec2);
    let mut sign = 0.;
    for i in 0..4 {
        let u = pts[(i + 1) % 4] - pts[i];
        let v = pts[(i + 3) % 4] - pts[i];
        let cross = u.perp_dot(v);
        ensure!(
            cross.abs() > 1e-12 * u.length() * v.length() && sign * cross >= 0.,
            "corners must form a strictly convex quadrilateral"
        );
        sign = cross;
    }
    // Unit square to quadrilateral. Solve the two projective coefficients
    // from the opposite corner, then invert for destination sampling.
    let [a, b, c, d] = pts;
    let u = b - c;
    let v = d - c;
    let delta = a + c - b - d;
    let g = delta.perp_dot(v) / u.perp_dot(v);
    let h = u.perp_dot(delta) / u.perp_dot(v);
    let inv = DMat3::from_cols(
        (b * (1. + g) - a).extend(g),
        (d * (1. + h) - a).extend(h),
        a.extend(1.),
    )
    .inverse();
    ensure!(inv.is_finite(), "singular corner pin");
    Ok(Box::new(move |im| {
        let scale = im.scale;
        let src = source.map_or(im.fitted, |r| {
            r * Vec4::new(scale.x, scale.y, scale.x, scale.y)
        });
        im.filter(|input, q, _| {
            let uv = inv * (q / scale).as_dvec2().extend(1.);
            if uv.z <= 0. {
                return Vec4::ZERO;
            }
            let pos = (uv.truncate() / uv.z).as_vec2();
            if pos.min_element() < 0. || pos.max_element() > 1. {
                return Vec4::ZERO;
            }
            input.sample(src.xy() + pos * src.zw(), true)
        });
    }))
}

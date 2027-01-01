use super::*;
use ironshot::glam::{Mat3, Vec3Swizzles};

pub(super) fn compile(kind: &str, p: &mut Params<'_>) -> Result<Op> {
    match kind {
        "invert" => Ok(point(|v| {
            (Vec3::splat(v.w) - v.truncate())
                .max(Vec3::ZERO)
                .extend(v.w)
        })),
        "grade" => grade(p),
        "hsl_secondary" => secondary(p),
        _ => key(p, kind == "chroma_key"),
    }
}

fn chroma(rgb: Vec3) -> Vec3 {
    (rgb - rgb.yzx()) / rgb.element_sum().max(1. / 255.)
}
fn key(p: &mut Params<'_>, green: bool) -> Result<Op> {
    let (target, level, spill) = if green {
        (
            chroma(p.rgb("screen", 0., 1., Vec3::Y)?),
            0.,
            p.unit("spill", 0.75)?,
        )
    } else {
        (Vec3::ZERO, p.unit("level", 0.)?, 0.)
    };
    let axis = (target - target.zxy()).normalize_or_zero();
    let side = (axis.yzx() - axis.zxy()) / 3.;
    let tolerance = p.unit("tolerance", if green { 0.08 } else { 0.02 })?;
    let feather = p.unit("feather", if green { 0.2 } else { 0.08 })?;
    let strength = p.unit("strength", 1.)?;
    let matte = p.toggle("matte", false)?;
    Ok(point(move |v| {
        let mut c = straight(v).clamp(Vec3::ZERO, Vec3::ONE);
        let luma = c.dot(Y);
        let distance = if green {
            chroma(c).distance(target) / 6f32.sqrt()
        } else {
            (luma - level).abs()
        };
        let d = distance.min(1.) - tolerance;
        let keep = if feather > 0. {
            smooth(d / feather)
        } else {
            f32::from(d > 0.)
        };
        let a = v.w * (1. - strength * (1. - keep));
        if matte {
            return Vec3::splat(a).extend(1.);
        }
        let extra = c.dot(axis) - c.dot(side).abs();
        if spill > 0. && extra > 0. {
            let clean = c - extra * (axis - axis.dot(Y));
            let fit = (luma / (luma - clean.min_element()).max(1e-12))
                .min((1. - luma) / (clean.max_element() - luma).max(1e-12));
            c = c.lerp(
                Vec3::splat(luma).lerp(clean, fit.clamp(0., 1.)),
                spill * strength,
            );
        }
        premul(c, a)
    }))
}

// Bradford chromatic adaptation. Normalize the Planckian locus at 6500 K
// so neutral controls are an exact identity in the linear Rec.709 basis.
fn balance(k: f32, tint: f32) -> Mat3 {
    if k == 6500. && tint == 0. {
        return Mat3::IDENTITY;
    }
    fn locus(k: f32) -> Vec2 {
        let r = 1000. / k;
        let x = if k <= 4000. {
            0.17991 + r * (0.8776956 - r * (0.2343589 + 0.2661239 * r))
        } else {
            0.24039 + r * (0.2226347 + r * (2.107038 - 3.025847 * r))
        };
        let y = if k <= 2222. {
            -0.20219684 + x * (2.1855583 - x * (1.3481102 + 1.1063814 * x))
        } else if k <= 4000. {
            -0.16748866 + x * (2.09137 - x * (1.3741859 + 0.9549476 * x))
        } else {
            -0.37001485 + x * (3.7511299 + x * (3.081758 * x - 5.873387))
        };
        vec2(x, y)
    }
    let xyz = Mat3::from_cols(
        vec3(0.412456, 0.212673, 0.019334),
        vec3(0.357576, 0.715152, 0.119192),
        vec3(0.180438, 0.072175, 0.950304),
    );
    let cone = Mat3::from_cols(
        vec3(0.8951, -0.7502, 0.0389),
        vec3(0.2664, 1.7135, -0.0685),
        vec3(-0.1614, 0.0367, 1.0296),
    );
    let basis = cone * xyz;
    let d65 = vec2(0.3127, 0.329);
    let white = |xy: Vec2| {
        let y = xy.y.min(0.99 - xy.x);
        vec3(xy.x, y, 1. - xy.x - y) / y
    };
    let source = d65 + (locus(k) - locus(6500.)) + vec2(0., 0.05 * tint);
    let gain = (cone * white(d65)) / (cone * white(source));
    basis.inverse() * Mat3::from_diagonal(gain) * basis
}

fn grade(p: &mut Params<'_>) -> Result<Op> {
    let exposure = p.number("stops", -16., 16., 0.)?.exp2();
    let adapt = balance(
        p.number("kelvin", 1667., 25000., 6500.)?,
        p.number("tint", -1., 1., 0.)?,
    );
    let lift = p.rgb("lift", -2., 2., Vec3::ZERO)?;
    let gamma = p.rgb("gamma", 0.5, 4., Vec3::ONE)?.recip();
    let gain = p.rgb("gain", 0., 8., Vec3::ONE)?;
    let contrast = p.number("contrast", 0., 4., 1.)?;
    let pivot = p.number("pivot", 0., 4., 0.18)?;
    let sat = p.number("saturation", 0., 4., 1.)?;
    let mix = p.unit("mix", 1.)?;
    let lms = Mat3::from_cols(
        vec3(0.41222146, 0.2119035, 0.08830246),
        vec3(0.53633255, 0.6806995, 0.28171885),
        vec3(0.051445994, 0.10739696, 0.6299787),
    );
    let rgb = lms.inverse();
    Ok(point(move |v| {
        let source = straight(v);
        let mut c = lift + (gain - lift) * (adapt * source) * exposure;
        if gamma != Vec3::ONE {
            for i in 0..3 {
                c[i] = c[i].abs().powf(gamma[i]).copysign(c[i]);
            }
        }
        c = c * contrast + pivot * (1. - contrast);
        if sat != 1. && c.max_element() != c.min_element() {
            let cone = (lms * c).map(f32::cbrt);
            let light = cone.dot(vec3(0.21045426, 0.7936178, -0.004072047));
            let adjusted = Vec3::splat(light).lerp(cone, sat);
            c = rgb * (adjusted * adjusted * adjusted);
        }
        premul(source.lerp(c.map(|x| x.clamp(-65504., 65504.)), mix), v.w)
    }))
}

fn fall(delta: f32, width: f32) -> f32 {
    if width > 0. {
        1. - smooth(delta / width)
    } else {
        f32::from(delta <= 1e-6)
    }
}
fn secondary(p: &mut Params<'_>) -> Result<Op> {
    let center = p.number("center", -3600., 3600., 0.)?;
    let radius = p.number("radius", 0., 180., 18.)?;
    let feather = p.number("feather", 0., 180., 12.)?;
    let low = p.unit("sat_min", 0.15)?;
    let high = p.unit("sat_max", 1.)?;
    let sf = p.unit("sat_feather", 0.08)?;
    let min = p.number("ev_min", -24., 24., -24.)?;
    let max = p.number("ev_max", -24., 24., 24.)?;
    let ef = p.number("ev_feather", 0., 8., 0.5)?;
    let hue = p.number("hue", -3600., 3600., 0.)? / 60.;
    let sat = p.number("saturation", 0., 4., 1.)?;
    let gain = p.number("stops", -8., 8., 0.)?.exp2();
    let invert = p.toggle("invert", true)?;
    let matte = p.toggle("matte", true)?;
    let mix = p.unit("mix", 1.)?;
    Ok(point(move |v| {
        let c = straight(v);
        let y = c.dot(Y);
        let base = c.min_element().min(0.);
        let t = (c - base).map(f32::sqrt);
        let hi = t.max_element();
        let lo = t.min_element();
        let range = hi - lo;
        let mut weight = 0.;
        let mut wet = c;
        if range > hi * 1e-6 && y > 0. {
            let s = range / (hi + lo);
            let h = if hi == t.x {
                (t.y - t.z) / range
            } else if hi == t.y {
                2. + (t.z - t.x) / range
            } else {
                4. + (t.x - t.y) / range
            };
            let d = (60. * h - center + 180.).rem_euclid(360.) - 180.;
            weight =
                fall(d.abs() - radius, feather) * fall(low - s, sf.min(low)) * fall(s - high, sf);
            let ev = (y / 0.18).log2();
            if min > -24. {
                weight *= fall(min - ev, ef)
            }
            if max < 24. {
                weight *= fall(ev - max, ef)
            }
            if hue != 0. || sat != 1. {
                let phase = vec3(0., 4., 2.) + h + hue;
                let wheel = phase.map(|x| ((x.rem_euclid(6.) - 3.).abs() - 1.).clamp(0., 1.));
                let t = Vec3::ONE + (s * sat).min(1.) * (2. * wheel - 1.);
                wet = base + t * t * ((y - base) / (t * t).dot(Y));
            }
        }
        if invert {
            weight = 1. - weight
        }
        if matte {
            return premul(Vec3::splat(weight), v.w);
        }
        premul(
            c.lerp((wet * gain).map(|x| x.clamp(-65504., 65504.)), weight * mix),
            v.w,
        )
    }))
}

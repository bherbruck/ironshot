//! The cube is loaded by the project resolver, once per media asset.
//! Interpolate the lookup and the dry/wet mix in the declared domain.
use super::*;

pub(super) fn compile(p: &mut Params<'_>, tables: &Luts) -> Result<Op> {
    let id = p
        .get("src")
        .and_then(Value::as_str)
        .context("lut.src must be a media ID")?;
    ensure!(
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "invalid lut.src media ID"
    );
    let lut = tables
        .get(id)
        .with_context(|| format!("unbound 3D LUT {id:?}"))?
        .clone();
    ensure!(
        lut.is_3d() && lut.size() <= 65,
        "expected a 3D LUT with edge 2..65"
    );
    let srgb = match p.get("space").and_then(Value::as_str) {
        Some("linear") => false,
        Some("srgb") => true,
        _ => bail!("lut.space must be linear or srgb"),
    };
    let mix = p.unit("strength", 1.)?;
    if mix == 0. {
        return Ok(Box::new(|_| {}));
    }
    Ok(point(move |v| {
        if v.w <= 0. {
            return Vec4::ZERO;
        }
        let mut dry = straight(v).map(clip);
        if srgb {
            dry = dry.map(encode);
        }
        let wet = dry.lerp(lut.sample(dry), mix);
        let rgb = if srgb { wet.map(decode) } else { wet };
        premul(rgb.map(clip), v.w)
    }))
}

fn clip(x: f32) -> f32 {
    x.clamp(-65504., 65504.)
}

// Extend both sRGB segments symmetrically. Signed grades can feed a LUT
// with a negative domain, and a table may itself return a negative channel.
fn encode(x: f32) -> f32 {
    if x.abs() <= 0.0031306685 {
        x * 12.92
    } else {
        // Keep unit white exact at the last lattice coordinate.
        let power = x.abs().powf(1. / 2.4);
        (power + 0.055 * (power - 1.)).copysign(x)
    }
}
fn decode(x: f32) -> f32 {
    if x.abs() <= 0.040448237 {
        x / 12.92
    } else {
        ((x.abs() + 0.055) / 1.055).powf(2.4).copysign(x)
    }
}

use super::{Homography, Quad, TrackingError};
use crate::{Frame, Lighting, shading::srgb};
use glam::{Vec2, Vec3, Vec4, vec2};

fn linear(frame: &Frame, i: usize) -> Vec3 {
    frame.linear.get(i).copied().unwrap_or_else(|| {
        let p = &frame.rgba[4 * i..];
        srgb([p[0], p[1], p[2]])
    })
}

// Filter in premultiplied space to prevent transparent texels from tinting
// the outline. Outside the last pixel center, hold the edge color.
pub(super) fn sample(frame: &Frame, p: Vec2) -> Vec4 {
    let p = (p - Vec2::splat(0.5)).clamp(
        Vec2::ZERO,
        vec2((frame.width - 1) as f32, (frame.height - 1) as f32),
    );
    let x = p.x as usize;
    let y = p.y as usize;
    let f = p.fract();
    let pixel = |x: usize, y: usize| {
        let i = y * frame.width + x;
        let alpha = frame.rgba[4 * i + 3] as f32 / 255.;
        linear(frame, i).extend(1.) * alpha
    };
    let row = |y| pixel(x, y).lerp(pixel((x + 1).min(frame.width - 1), y), f.x);
    row(y).lerp(row((y + 1).min(frame.height - 1)), f.y)
}

/// Project a straight-alpha overlay onto a convex quad, clipping to the plate.
/// Source-over blending uses linear RGB (sRGB decoded for byte-only frames).
/// Pass the plate's view transform in `lighting`. For ordinary sRGB footage,
/// set [crate::ToneMap::Clip] and zero exposure. Geometry picks remain intact.
pub fn corner_pin(
    plate: &mut Frame,
    overlay: &Frame,
    quad: Quad,
    opacity: f32,
    lighting: &Lighting,
) -> Result<(), TrackingError> {
    if !(0.0..=1.0).contains(&opacity) {
        return Err(TrackingError::InvalidSettings);
    }
    let size = vec2(overlay.width as f32, overlay.height as f32);
    let source = [Vec2::ZERO, vec2(size.x, 0.), size, vec2(0., size.y)];
    let inverse = Homography::between(quad, source)?;
    let lo = quad.into_iter().reduce(Vec2::min).unwrap().floor();
    let hi = quad.into_iter().reduce(Vec2::max).unwrap().ceil();
    for y in lo.y as usize..(hi.y as usize).min(plate.height) {
        for x in lo.x as usize..(hi.x as usize).min(plate.width) {
            let pixel = vec2(x as f32, y as f32);
            let mut covered = Vec2::ZERO;
            let mut count = 0.;
            for dy in [0.25, 0.75] {
                for dx in [0.25, 0.75] {
                    let offset = vec2(dx, dy);
                    if let Some(p) = inverse.map(pixel + offset)
                        && p.min_element() >= 0.
                        && p.cmplt(size).all()
                    {
                        count += 1.;
                        covered += offset;
                    }
                }
            }
            if count == 0. {
                continue;
            }
            let Some(p) = inverse.map(pixel + covered / count) else {
                continue;
            };
            let value = sample(overlay, p) * (count * 0.25 * opacity);
            let i = y * plate.width + x;
            blend(plate, i, value, lighting);
        }
    }
    Ok(())
}

pub(super) fn blend(plate: &mut Frame, i: usize, value: Vec4, lighting: &Lighting) {
    if value.w <= 0. {
        return;
    }
    let base_alpha = plate.rgba[4 * i + 3] as f32 / 255. * (1. - value.w);
    let alpha = value.w + base_alpha;
    let rgb = (value.truncate() + linear(plate, i) * base_alpha) / alpha;
    if let Some(px) = plate.linear.get_mut(i) {
        *px = rgb;
    }
    let mut bytes = lighting.rgba(rgb);
    bytes[3] = (alpha * 255.).round() as u8;
    plate.rgba[4 * i..4 * i + 4].copy_from_slice(&bytes);
}

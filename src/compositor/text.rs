use std::sync::Arc;

use super::*;

/// Cached, tightly cropped glyph coverage. Local (0,0) is the top-left ink
/// corner. Supports horizontal pair kerning and explicit line breaks. Scripts
/// requiring contextual shaping need a pre-shaped outline instead.
#[derive(Clone, Debug)]
pub struct Text {
    width: usize,
    height: usize,
    pixels: Arc<[u8]>,
}

impl Text {
    pub fn new(font: &Font, text: &str, px: f32) -> Result<Self, GraphicsError> {
        const LIMIT: usize = 16 * 1024 * 1024;
        if !(1.0..=1024.0).contains(&px) || text.len() > 65536 {
            return Err(GraphicsError::Text);
        }
        let leading = font
            .horizontal_line_metrics(px)
            .map_or(px, |m| m.new_line_size);
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = Vec2::splat(f32::NEG_INFINITY);
        let mut glyphs = Vec::new();
        let mut budget = LIMIT;
        for (line, chars) in text.lines().enumerate() {
            let mut x = 0.;
            let mut last = None;
            let baseline = (line as f32 * leading).round();
            for c in chars.chars() {
                let m = font.metrics(c, px);
                x += last
                    .and_then(|a| font.horizontal_kern(a, c, px))
                    .unwrap_or(0.);
                last = Some(c);
                if m.width > 0 && m.height > 0 {
                    budget = budget
                        .checked_sub(m.width.saturating_mul(m.height))
                        .ok_or(GraphicsError::Text)?;
                    let origin = vec2(
                        x.round() + m.xmin as f32,
                        baseline - m.ymin as f32 - m.height as f32,
                    );
                    min = min.min(origin);
                    max = max.max(origin + vec2(m.width as f32, m.height as f32));
                    glyphs.push((c, origin));
                }
                x += m.advance_width;
            }
        }
        let [width, height] = (max - min).as_uvec2().to_array().map(|x| x as usize);
        if width == 0 || height == 0 || width.saturating_mul(height) > LIMIT {
            return Err(GraphicsError::Text);
        }
        let mut pixels = vec![0_u8; width * height];
        for (c, origin) in glyphs {
            let (m, bitmap) = font.rasterize(c, px);
            let [left, top] = (origin - min).as_uvec2().to_array().map(|x| x as usize);
            if left + m.width > width || top + m.height > height {
                return Err(GraphicsError::Text);
            }
            for (y, row) in bitmap.chunks_exact(m.width).enumerate() {
                let start = (y + top) * width + left;
                for (dst, &a) in pixels[start..].iter_mut().zip(row) {
                    *dst += ((255 - *dst as u16) * a as u16 / 255) as u8;
                }
            }
        }
        Ok(Self {
            width,
            height,
            pixels: pixels.into(),
        })
    }

    pub fn size(&self) -> Vec2 {
        vec2(self.width as f32, self.height as f32)
    }

    fn at(&self, x: i32, y: i32) -> f32 {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return 0.;
        }
        f32::from(self.pixels[y as usize * self.width + x as usize])
    }

    pub(super) fn paint(&self, mask: &mut Mask, pose: Affine2) {
        let inverse = pose.inverse();
        let width = mask.width() as usize;
        for (y, row) in mask.data_mut().chunks_exact_mut(width).enumerate() {
            for (x, a) in row.iter_mut().enumerate() {
                let p = inverse.transform_point2(vec2(x as f32 + 0.5, y as f32 + 0.5))
                    - Vec2::splat(0.5);
                if p.min_element() < -1. || p.cmpge(self.size()).any() {
                    continue;
                }
                let [u, v] = p.floor().as_ivec2().to_array();
                let f = p - p.floor();
                let line = |v| self.at(u, v) * (1. - f.x) + self.at(u + 1, v) * f.x;
                *a = (line(v) * (1. - f.y) + line(v + 1) * f.y).round() as u8;
            }
        }
    }
}

/// A reusable, self-sizing lower-left title with an opaque backing and accent.
/// Construct once per caption and viewport size, then fade the entire group.
pub struct Title {
    canvas: (u32, u32),
    origin: (usize, usize),
    width: usize,
    colors: Vec<Vec3>,
}

impl Title {
    pub fn new(
        font_bytes: &[u8],
        text: &str,
        width: u32,
        height: u32,
    ) -> Result<Self, GraphicsError> {
        if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
            return Err(GraphicsError::Size);
        }
        let font =
            Font::from_bytes(font_bytes, FontSettings::default()).map_err(GraphicsError::Font)?;
        let resolution = height.min(width) as f32;
        let px = (resolution / 18.).max(1.);
        let text = Text::new(&font, text, px)?;
        let margin = (resolution * 0.055).round() as usize;
        let pad = (px * 0.55).round() as usize;
        let accent = (px * 0.11).ceil() as usize;
        let available =
            vec2(width as f32, height as f32) - Vec2::splat((2 * (margin + pad)) as f32);
        let scale = (available / text.size()).min_element().min(1.);
        if scale <= 0. {
            return Err(GraphicsError::Size);
        }
        let size = (text.size() * scale).ceil().min(available).as_uvec2();
        let mut mask = Mask::new(size.x, size.y).ok_or(GraphicsError::Size)?;
        text.paint(&mut mask, Affine2::from_scale(Vec2::splat(scale)));
        let w = size.x as usize + 2 * pad;
        let h = size.y as usize + 2 * pad;
        let mut colors = vec![Vec3::new(0.006, 0.011, 0.018); w * h];
        for row in colors.chunks_exact_mut(w) {
            row[..accent.min(pad)].fill(Vec3::new(2.5, 0.36, 0.04));
        }
        for (y, row) in mask.data().chunks_exact(size.x as usize).enumerate() {
            let start = (pad + y) * w + pad;
            for (dst, &a) in colors[start..].iter_mut().zip(row) {
                *dst = dst.lerp(Vec3::splat(3.), f32::from(a) / 255.);
            }
        }
        Ok(Self {
            canvas: (width, height),
            origin: (margin, height as usize - margin - h),
            width: w,
            colors,
        })
    }

    /// Apply after scene rendering. Opacity is clamped to 0..=1.
    pub fn draw(
        &self,
        frame: &mut Frame,
        lighting: &Lighting,
        opacity: f32,
    ) -> Result<(), GraphicsError> {
        if frame.linear().is_none() {
            return Err(GraphicsError::MissingLinear);
        }
        if self.canvas != (frame.width(), frame.height()) {
            return Err(GraphicsError::Size);
        }
        if !opacity.is_finite() {
            return Err(GraphicsError::InvalidLayer);
        }
        let (x, y) = self.origin;
        let opacity = opacity.clamp(0., 1.);
        for (row, pixels) in self.colors.chunks_exact(self.width).enumerate() {
            let first = (row + y) * frame.width + x;
            for (offset, &color) in pixels.iter().enumerate() {
                over(frame, lighting, first + offset, color, opacity);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transformed_glyph_coverage_keeps_subpixel_placement() {
        let text = Text {
            width: 2,
            height: 1,
            pixels: Arc::from([255, 0]),
        };
        let mut mask = Mask::new(3, 2).unwrap();
        text.paint(&mut mask, Affine2::from_translation(vec2(0.5, 1.)));
        assert_eq!(mask.data(), &[0, 0, 0, 128, 128, 0]);
    }
}

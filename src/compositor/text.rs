use super::*;

/// A reusable, self-sizing lower-left title with an opaque backing and accent.
/// Construct once per caption and viewport size, then fade the entire group.
pub struct Title {
    canvas: (u32, u32),
    origin: (usize, usize),
    width: usize,
    colors: Vec<Vec3>,
}

impl Title {
    /// Shape one caption using the first face in a font file.
    pub fn new(
        font_bytes: &[u8],
        text: &str,
        width: u32,
        height: u32,
    ) -> Result<Self, GraphicsError> {
        let font = Font::from_bytes(font_bytes, FontSettings::default())?;
        Self::layout(&font, text, width, height, &TextSettings::default())
    }

    /// Select a font collection face, language, features or fallback fonts
    /// through the same layout options as [`Text::layout`].
    pub fn layout(
        font: &Font,
        text: &str,
        width: u32,
        height: u32,
        settings: &TextSettings<'_>,
    ) -> Result<Self, GraphicsError> {
        if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
            return Err(GraphicsError::Size);
        }
        let resolution = height.min(width) as f32;
        let px = (resolution / 18.).max(1.);
        let text = Text::layout(font, text, px, settings)?;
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
        mask.fill_path(
            text.outline(),
            FillRule::Winding,
            true,
            Transform::from_scale(scale, scale),
        );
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

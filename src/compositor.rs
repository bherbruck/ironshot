//! Keyframed 2D overlays in linear light. Coordinates are pixels from the top left.
//!
//! Enable [`Frame::enable_linear`] before rendering the scene. Then call
//! [`composite`] after denoising, before export. Layers are ordered back to
//! front. Only coverage is rasterized to bytes, so HDR colors survive grading.
//! The scene's depth and picking buffers pass through untouched.
//!
//! To slide an orange marker across a transparent film, animate its translation.
//!
//! ```
//! use std::time::Duration;
//! use ironshot::{Frame, Lighting, animation::{Channel, Keyframe},
//!     compositor::{Layer, PathBuilder, composite}, glam::{vec2, vec3}};
//!
//! let mut marker = Layer::new(
//!     PathBuilder::from_circle(0., 0., 12.).unwrap(),
//!     vec3(1., 0.15, 0.),
//! );
//! marker.placement.translation = Some(Channel::new([
//!     Keyframe::new(Duration::ZERO, vec2(16., 32.)),
//!     Keyframe::new(Duration::from_secs(1), vec2(112., 32.)),
//! ])?);
//! let mut frame = Frame::new(128, 64)?;
//! frame.enable_linear();
//! composite(&mut frame, &Lighting::default(), &[marker], Duration::from_millis(500))?;
//! assert_eq!(frame.rgba()[4 * (32 * 128 + 64) + 3], 255);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! See `examples/titles.rs` for an animated text reveal over a mechanical assembly.

pub mod graph;
mod shape;
mod text;

pub use self::shape::{Font, FontSettings, Text, TextAlign, TextDirection, TextSettings};
pub use self::text::Title;
pub use rustybuzz::{Feature, Language};
pub use tiny_skia::{FillRule, LineCap, LineJoin, Path, PathBuilder, Rect, Stroke, StrokeDash};

use std::time::Duration;

use glam::{Affine2, Vec2, Vec3, vec2};
use thiserror::Error;
use tiny_skia::{Mask, Transform};

use crate::{
    Frame, Lighting,
    animation::{Channel, Interpolate},
};

#[derive(Debug, Error)]
pub enum GraphicsError {
    #[error("call Frame::enable_linear before rendering a scene with overlays")]
    MissingLinear,
    #[error("invalid overlay dimensions")]
    Size,
    #[error("invalid font: {0}")]
    Font(&'static str),
    #[error(
        "text requires visible outlines, finite spacing, 1..=1024 px size and at most 65536 bytes and one million segments"
    )]
    Text,
    #[error("invalid stroke or empty outline")]
    Stroke,
    #[error("colors must be nonnegative and all layer properties must be finite")]
    InvalidLayer,
}

impl Interpolate for Vec2 {
    fn is_valid(self) -> bool {
        self.is_finite()
    }
    fn delta(self, end: Self) -> f64 {
        self.as_dvec2().distance(end.as_dvec2())
    }
    fn advance(self, end: Self, distance: f64, delta: f64) -> Self {
        self.as_dvec2()
            .lerp(end.as_dvec2(), distance / delta)
            .as_vec2()
    }
}

/// Scale and rotate around a local pivot, then translate and apply the base affine.
/// Rotation is in radians, positive clockwise. Omitted tracks are identity.
#[derive(Clone, Debug)]
pub struct Placement {
    pub base: Affine2,
    pub pivot: Vec2,
    pub translation: Option<Channel<Vec2>>,
    pub scale: Option<Channel<Vec2>>,
    pub rotation: Option<Channel<f32>>,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            base: Affine2::IDENTITY,
            pivot: Vec2::ZERO,
            translation: None,
            scale: None,
            rotation: None,
        }
    }
}

impl Placement {
    pub fn sample(&self, time: Duration) -> Affine2 {
        let translation = self
            .translation
            .as_ref()
            .map_or(Vec2::ZERO, |c| c.sample(time));
        let scale = self.scale.as_ref().map_or(Vec2::ONE, |c| c.sample(time));
        let angle = self.rotation.as_ref().map_or(0., |c| c.sample(time));
        self.base
            * Affine2::from_scale_angle_translation(scale, angle, translation + self.pivot)
            * Affine2::from_translation(-self.pivot)
    }
}

#[derive(Clone, Debug)]
pub enum Shape {
    Path(Path, FillRule),
    Text(Text),
}

impl From<Path> for Shape {
    fn from(path: Path) -> Self {
        Self::Path(path, FillRule::Winding)
    }
}

impl From<Text> for Shape {
    fn from(text: Text) -> Self {
        Self::Text(text)
    }
}

/// An animated coverage mask relative to its layer. Inversion cuts a hole.
#[derive(Clone, Debug)]
pub struct Matte {
    pub shape: Shape,
    pub placement: Placement,
    pub inverted: bool,
}

impl Matte {
    pub fn new(shape: impl Into<Shape>) -> Self {
        Self {
            shape: shape.into(),
            placement: Placement::default(),
            inverted: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub shape: Shape,
    /// Straight scene-linear RGB, including values above one.
    pub color: Vec3,
    pub placement: Placement,
    pub opacity: f32,
    /// Multiplies the static opacity.
    pub fade: Option<Channel<f32>>,
    pub matte: Option<Matte>,
}

impl Layer {
    pub fn new(shape: impl Into<Shape>, color: Vec3) -> Self {
        Self {
            shape: shape.into(),
            color,
            placement: Placement::default(),
            opacity: 1.,
            fade: None,
            matte: None,
        }
    }

    /// Expand the stroke once in local coordinates. Open paths, dashes, joins
    /// and end caps use the same affine and matte as filled shapes.
    pub fn stroke(path: &Path, style: &Stroke, color: Vec3) -> Result<Self, GraphicsError> {
        let dashed;
        let path = if let Some(dash) = &style.dash {
            dashed = path.dash(dash, 1.).ok_or(GraphicsError::Stroke)?;
            &dashed
        } else {
            path
        };
        let outline = path.stroke(style, 1.).ok_or(GraphicsError::Stroke)?;
        Ok(Self::new(outline, color))
    }
}

impl Shape {
    fn bounds(&self) -> (Vec2, Vec2) {
        match self {
            Self::Path(path, _) => {
                let b = path.bounds();
                (vec2(b.left(), b.top()), vec2(b.right(), b.bottom()))
            }
            Self::Text(text) => (Vec2::ZERO, text.size()),
        }
    }

    fn coverage(&self, width: u32, height: u32, pose: Affine2) -> Result<Mask, GraphicsError> {
        let mut mask = Mask::new(width, height).ok_or(GraphicsError::Size)?;
        if !pose.is_finite() {
            return Err(GraphicsError::InvalidLayer);
        }
        if pose.matrix2.determinant() == 0. {
            return Ok(mask);
        }
        let (path, rule) = match self {
            Self::Path(path, rule) => (path, *rule),
            Self::Text(text) => (text.outline(), FillRule::Winding),
        };
        let [a, b, c, d, x, y] = pose.to_cols_array();
        mask.fill_path(path, rule, true, Transform::from_row(a, b, c, d, x, y));
        Ok(mask)
    }
}

// Keep the alpha plane straight, including over transparent film and holdouts.
fn over(frame: &mut Frame, lighting: &Lighting, i: usize, color: Vec3, alpha: f32) {
    if alpha <= 0. {
        return;
    }
    let pixel = &mut frame.rgba[i * 4..i * 4 + 4];
    let background = (1. - alpha) * f32::from(pixel[3]) / 255.;
    let total = alpha + background;
    let rgb = frame.linear[i].lerp(color, alpha / total);
    frame.linear[i] = rgb;
    pixel.copy_from_slice(&lighting.rgba(rgb));
    pixel[3] = (255. * total).round() as u8;
}

/// Draw onto a freshly rendered frame. Sampling is absolute, so seeking needs
/// no warmup. Coverage storage is limited to each layer's visible bounds.
pub fn composite(
    frame: &mut Frame,
    lighting: &Lighting,
    layers: &[Layer],
    time: Duration,
) -> Result<(), GraphicsError> {
    if frame.linear().is_none() {
        return Err(GraphicsError::MissingLinear);
    }
    draw_layers(
        frame.width,
        frame.height,
        layers,
        time,
        |i, color, alpha| {
            over(frame, lighting, i, color, alpha);
        },
    )
}

// Both the frame overlay and graph source use exactly the same text,
// placement, matte and rasterization semantics.
fn draw_layers(
    width: usize,
    height: usize,
    layers: &[Layer],
    time: Duration,
    mut draw: impl FnMut(usize, Vec3, f32),
) -> Result<(), GraphicsError> {
    for layer in layers {
        let pose = layer.placement.sample(time);
        let opacity = layer.opacity * layer.fade.as_ref().map_or(1., |c| c.sample(time));
        if !opacity.is_finite()
            || !pose.is_finite()
            || !layer.color.is_finite()
            || layer.color.min_element() < 0.
        {
            return Err(GraphicsError::InvalidLayer);
        }
        if opacity <= 0. || pose.matrix2.determinant() == 0. {
            continue;
        }

        let (min, max) = layer.shape.bounds();
        let center = pose.transform_point2((max + min) * 0.5);
        let half = pose.matrix2.abs() * ((max - min) * 0.5);
        let start = (center - half).floor().max(Vec2::ZERO);
        let end = (center + half)
            .ceil()
            .min(vec2(width as f32, height as f32));
        let [w, h] = (end - start).as_uvec2().to_array();
        if w == 0 || h == 0 {
            continue;
        }
        let local = Affine2::from_translation(-start) * pose;
        let coverage = layer.shape.coverage(w, h, local)?;
        let matte = if let Some(matte) = &layer.matte {
            let mut coverage = matte
                .shape
                .coverage(w, h, local * matte.placement.sample(time))?;
            if matte.inverted {
                coverage.invert();
            }
            Some(coverage)
        } else {
            None
        };

        let first = start.y as usize * width + start.x as usize;
        for (y, row) in coverage.data().chunks_exact(w as usize).enumerate() {
            for (x, &a) in row.iter().enumerate() {
                if a == 0 {
                    continue;
                }
                let mut alpha = opacity.min(1.) * f32::from(a) / 255.;
                if let Some(mask) = &matte {
                    alpha *= f32::from(mask.data()[y * w as usize + x]) / 255.;
                }
                draw(first + y * width + x, layer.color, alpha);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

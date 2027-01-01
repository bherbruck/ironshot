//! Typed, reusable compositing graphs. Connections carry either a scene-linear
//! [Image] or a scalar [Mask]. Build and [compile](Image::compile) once, then
//! supply a freshly rendered frame for each timestamp.
//!
//! ```
//! use ironshot::{Frame, Lighting, compositor::graph::{Image, Mask}, glam::vec3};
//! use std::time::Duration;
//! let part = Image::input().mask(&Mask::object(1).feather(1.));
//! let backdrop = Image::solid(vec3(0.02, 0.03, 0.07), 1.);
//! let graph = part.over(&backdrop).compile()?;
//! let mut frame = Frame::new(128, 96)?;
//! frame.enable_linear();
//! // Render the scene into frame here.
//! graph.apply(&mut frame, &Lighting::default(), Duration::ZERO)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Input and output pixels have **straight** alpha. Filters and geometric
//! operations work on premultiplied floating-point pixels, avoiding dark
//! fringes and preserving HDR. The final write leaves scene IDs, face labels
//! and depth untouched, including when an image has been transformed.

mod color;
mod eval;
mod filter;
#[cfg(test)]
mod tests;

use super::{GraphicsError, Layer, Matte, Placement};
use crate::{Frame, animation::Channel};
pub use color::{Blend, Grade, Keyer};
pub use eval::Composite;
pub use filter::Glow;
use glam::{Vec2, Vec3, Vec4};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum CompositeError {
    #[error("enable linear RGB before rendering a compositing source")]
    MissingLinear,
    #[error("all compositing plates must match the frame dimensions")]
    Size,
    #[error("auxiliary plate {0} was not provided")]
    MissingPlate(usize),
    #[error("invalid compositing parameter: {0}")]
    Invalid(&'static str),
    #[error("compositing exceeded 256 levels of dependencies")]
    Depth,
    #[error("a compositing result contains nonfinite values")]
    NonFinite,
    #[error(transparent)]
    Graphics(#[from] GraphicsError),
}

/// Floating-point scene-linear RGBA in row-major order from the upper left.
/// Straight alpha stays in [0,1]. Signed and HDR color channels are retained.
#[derive(Clone, Debug)]
pub struct LinearImage {
    width: u32,
    height: u32,
    pixels: Arc<Vec<Vec4>>,
}

impl LinearImage {
    pub fn new(width: u32, height: u32, pixels: Vec<Vec4>) -> Result<Self, CompositeError> {
        if !(1..=8192).contains(&width)
            || !(1..=8192).contains(&height)
            || pixels.len() != width as usize * height as usize
        {
            return Err(CompositeError::Size);
        }
        if pixels
            .iter()
            .any(|p| !p.is_finite() || !(0.0..=1.).contains(&p.w))
        {
            return Err(CompositeError::Invalid(
                "expected finite RGBA and unit alpha",
            ));
        }
        Ok(Self {
            width,
            height,
            pixels: Arc::new(pixels),
        })
    }
    pub fn from_frame(frame: &Frame) -> Result<Self, CompositeError> {
        let linear = frame.linear().ok_or(CompositeError::MissingLinear)?;
        let pixels = linear
            .iter()
            .zip(frame.rgba().as_chunks::<4>().0)
            .map(|(&rgb, p)| rgb.extend(f32::from(p[3]) / 255.))
            .collect();
        Self::new(frame.width(), frame.height(), pixels)
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn pixels(&self) -> &[Vec4] {
        &self.pixels
    }
}

#[derive(Debug, Clone)]
enum Op {
    Input,
    Plate(usize),
    Static(LinearImage),
    Solid(Vec4),
    Gradient(Vec2, Vec2, Vec3, Vec3),
    Layers(Arc<[Layer]>),
    Object(u32, Option<u32>),
    Depth(f32, f32),
    Matte(Arc<Matte>),
    Alpha,
    Luma(f32, f32),
    Invert,
    Combine(Combine),
    Paint(Vec3),
    Gray,
    Expand(i32),
    Mask,
    Mix,
    Blend(Blend),
    Grade(Grade),
    Key(Keyer),
    Opacity(f32),
    Fade(Channel<f32>),
    Transform(Arc<Placement>),
    Blur(f32),
    Directional(Vec2, u16),
    Glow(Glow),
}

#[derive(Debug, Clone, Copy)]
enum Combine {
    Intersect,
    Union,
    Subtract,
}

#[derive(Debug)]
struct Node {
    op: Op,
    args: Box<[Arc<Node>]>,
}

fn node<const N: usize>(op: Op, args: [&Arc<Node>; N]) -> Arc<Node> {
    Arc::new(Node {
        op,
        args: Box::new(args.map(Arc::clone)),
    })
}

/// An immutable image connection. Clones share the same upstream computation.
#[derive(Clone, Debug)]
#[must_use]
pub struct Image(Arc<Node>);

/// A single coverage channel. White selects a pixel.
#[derive(Clone, Debug)]
#[must_use]
pub struct Mask(Arc<Node>);

impl Image {
    /// The primary frame passed to the composite.
    pub fn input() -> Self {
        Self(node(Op::Input, []))
    }
    /// A frame supplied at runtime by [Composite::apply_with].
    pub fn plate(index: usize) -> Self {
        Self(node(Op::Plate(index), []))
    }
    /// An immutable source at output resolution.
    pub fn still(image: LinearImage) -> Self {
        Self(node(Op::Static(image), []))
    }
    pub fn solid(rgb: Vec3, alpha: f32) -> Self {
        Self(node(Op::Solid(rgb.extend(alpha)), []))
    }
    /// Opaque gradient between two points in pixel coordinates.
    pub fn gradient(start: Vec2, end: Vec2, a: Vec3, b: Vec3) -> Self {
        Self(node(Op::Gradient(start, end, a, b), []))
    }
    /// Animated paths and titles on transparent film in back-to-front order.
    pub fn layers(layers: impl Into<Arc<[Layer]>>) -> Self {
        Self(node(Op::Layers(layers.into()), []))
    }
    pub fn alpha(&self) -> Mask {
        Mask(node(Op::Alpha, [&self.0]))
    }
    /// Smooth luminance selection multiplied by the image's coverage.
    pub fn luma(&self, low: f32, high: f32) -> Mask {
        Mask(node(Op::Luma(low, high), [&self.0]))
    }
    /// Multiply alpha by the supplied coverage, keeping straight color.
    pub fn mask(&self, mask: &Mask) -> Self {
        Self(node(Op::Mask, [&self.0, &mask.0]))
    }
    pub fn opacity(&self, opacity: f32) -> Self {
        Self(node(Op::Opacity(opacity), [&self.0]))
    }
    /// Animate opacity. Overshooting curves clamp to the unit interval.
    pub fn fade(&self, channel: Channel<f32>) -> Self {
        Self(node(Op::Fade(channel), [&self.0]))
    }
    /// Source-over. This image is the foreground.
    pub fn over(&self, background: &Self) -> Self {
        self.blend(background, Blend::Normal)
    }
    /// Blend straight colors only where foreground and background overlap.
    pub fn blend(&self, background: &Self, mode: Blend) -> Self {
        Self(node(Op::Blend(mode), [&self.0, &background.0]))
    }
    /// Crossfade premultiplied images. A white mask selects `other`.
    pub fn mix(&self, other: &Self, mask: &Mask) -> Self {
        Self(node(Op::Mix, [&self.0, &other.0, &mask.0]))
    }
    pub fn grade(&self, grade: Grade) -> Self {
        Self(node(Op::Grade(grade), [&self.0]))
    }
    pub fn key(&self, keyer: Keyer) -> Self {
        Self(node(Op::Key(keyer), [&self.0]))
    }
    pub fn transform(&self, placement: Placement) -> Self {
        Self(node(Op::Transform(Arc::new(placement)), [&self.0]))
    }
    /// Gaussian standard deviation in output pixels.
    pub fn blur(&self, sigma_px: f32) -> Self {
        Self(node(Op::Blur(sigma_px), [&self.0]))
    }
    /// Symmetric motion blur along a full shutter displacement, in pixels.
    pub fn directional_blur(&self, displacement: Vec2, samples: u16) -> Self {
        Self(node(Op::Directional(displacement, samples), [&self.0]))
    }
    pub fn glow(&self, settings: Glow) -> Self {
        Self(node(Op::Glow(settings), [&self.0]))
    }
    pub fn shadow(&self, offset: Vec2, sigma_px: f32, color: Vec3, opacity: f32) -> Self {
        let shade = self
            .alpha()
            .feather(sigma_px)
            .transform(Placement {
                base: glam::Affine2::from_translation(offset),
                ..Default::default()
            })
            .paint(color)
            .opacity(opacity);
        self.over(&shade)
    }
    /// Freeze the graph into a dependency-ordered reusable program.
    pub fn compile(&self) -> Result<Composite, CompositeError> {
        Composite::compile(&self.0)
    }
}

impl Mask {
    /// Select a picking ID in the primary frame. ID zero selects the backdrop.
    pub fn object(id: u32) -> Self {
        Self(node(Op::Object(id, None), []))
    }
    pub fn face(id: u32, face: u32) -> Self {
        Self(node(Op::Object(id, Some(face)), []))
    }
    /// Select distant surfaces by projected NDC depth, fading from zero at
    /// `near` to one at `far`. Pixels without geometry are excluded.
    pub fn depth(near: f32, far: f32) -> Self {
        Self(node(Op::Depth(near, far), []))
    }
    pub fn matte(matte: Matte) -> Self {
        Self(node(Op::Matte(Arc::new(matte)), []))
    }
    pub fn invert(&self) -> Self {
        Self(node(Op::Invert, [&self.0]))
    }
    pub fn intersect(&self, other: &Self) -> Self {
        Self(node(Op::Combine(Combine::Intersect), [&self.0, &other.0]))
    }
    pub fn union(&self, other: &Self) -> Self {
        Self(node(Op::Combine(Combine::Union), [&self.0, &other.0]))
    }
    pub fn subtract(&self, other: &Self) -> Self {
        Self(node(Op::Combine(Combine::Subtract), [&self.0, &other.0]))
    }
    pub fn feather(&self, sigma_px: f32) -> Self {
        Self(node(Op::Blur(sigma_px), [&self.0]))
    }
    /// Positive values dilate and negative values erode, using a square kernel.
    pub fn expand(&self, radius: i32) -> Self {
        Self(node(Op::Expand(radius), [&self.0]))
    }
    pub fn transform(&self, placement: Placement) -> Self {
        Self(node(Op::Transform(Arc::new(placement)), [&self.0]))
    }
    /// A colored layer with this mask as alpha.
    pub fn paint(&self, color: Vec3) -> Image {
        Image(node(Op::Paint(color), [&self.0]))
    }
    /// Opaque linear grayscale for inspecting or exporting a matte.
    pub fn grayscale(&self) -> Image {
        Image(node(Op::Gray, [&self.0]))
    }
}

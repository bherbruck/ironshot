//! Procedural materials compiled into ordinary [`TextureSet`](crate::texture::TextureSet) maps.
//!
//! [Signal] is a cheap, immutable handle. Clone it to share one source across
//! multiple outputs. The baker visits each distinct node once per UV sample,
//! in dependency order, with no recursive calls or allocations per sample.
//! Baked maps are independent of this graph and can be shared between instances.
//!
//! [Scalar], [Color] and [Uv] provide typed connections. For animation,
//! compile the graph once and bind the requested absolute time per frame.
//! [Shader::bake_linear] preserves signed and HDR signals for intermediate
//! maps, displacement and other CPU processing.
//!
//! ```
//! use ironshot::nodes::{MaterialGraph, Output, Scalar, Uv};
//! use ironshot::glam::Vec2;
//! use std::time::Duration;
//!
//! let phase = Scalar::phase(Duration::from_secs(3));
//! let coords = Uv::mesh() + Uv::combine(phase, 0.);
//! let graph = MaterialGraph {
//!     roughness: Some(coords.noise([5, 8], 3, 19).into()),
//!     ..Default::default()
//! };
//! let program = graph.compile()?;
//! let frame = program.at(Duration::from_secs(1))?;
//! let sample = frame.sample_linear(Output::Roughness, Vec2::ZERO)?;
//! assert!(sample.x >= 0. && sample.x <= 1.);
//! # Ok::<(), ironshot::nodes::GraphError>(())
//! ```
//!
//! ```
//! use ironshot::nodes::{MaterialGraph, Signal};
//! use ironshot::glam::Vec2;
//! let lines = Signal::wave(Vec2::new(48., 2.), 0.0);
//! let graph = MaterialGraph {
//!     roughness: Some(lines.mix(0.18, 0.51)),
//!     metallic: Some(1.0.into()),
//!     ..Default::default()
//! };
//! let maps = graph.bake(256, 128)?;
//! assert!(maps.metallic_roughness.is_some());
//! # Ok::<(), ironshot::nodes::GraphError>(())
//! ```

#[cfg(test)]
mod animated_tests;
mod bake;
mod field;
mod input;
mod pattern;
mod socket;
#[cfg(test)]
mod tests;

use crate::Material;
pub use bake::{BakeOptions, CompiledGraph, Output, Shader};
pub use field::{FloatTexture, Weave};
use glam::{Vec2, Vec3};
pub use input::Inputs;
pub use pattern::Voronoi;
pub use socket::{Color, Scalar, Socket, Uv, WeaveOutputs};
use std::{
    ops::{Add, Mul},
    sync::Arc,
};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GraphError {
    #[error("texture dimensions must be in 1..=8192 and samples per axis in 1..=4")]
    Dimensions,
    #[error("invalid material node: {0}")]
    Parameter(&'static str),
    #[error("material graph exceeds 256 levels of dependencies")]
    Depth,
    #[error("non-finite output from material node {0}")]
    NonFinite(usize),
    #[error(transparent)]
    Texture(#[from] crate::texture::TextureError),
}

/// All signals evaluate to linear RGB. Scalar signals replicate one value
/// across all channels. Scalar inputs use the red component of a color.
#[derive(Debug, Clone)]
pub struct Signal(Arc<Node>);

#[derive(Debug)]
struct Node {
    op: Op,
    inputs: Box<[Signal]>,
}

#[derive(Debug)]
enum Op {
    Uniform(input::Driver),
    Mapped(field::Field),
    Math(socket::Math),
    Constant(Vec3),
    Radius(Vec2),
    Axis(usize),
    Noise([u32; 2], u8, u32),
    Voronoi([u32; 2], u32, Voronoi),
    Wave(Vec2),
    Rings(Vec2, f32),
    Ramp(Box<[(f32, Vec3)]>),
    Smoothstep(f32, f32),
    Mix,
    Add,
    Multiply,
}

impl Signal {
    /// Treat the red channel of this legacy signal as a scalar socket.
    pub fn scalar(&self) -> Scalar {
        Scalar::red_channel(self)
    }

    /// Reuse an existing RGB signal in a typed expression.
    pub fn color(&self) -> Color {
        Color::from_signal(self.clone())
    }

    fn new<const N: usize>(op: Op, inputs: [Signal; N]) -> Self {
        Self(Arc::new(Node {
            op,
            inputs: Box::new(inputs),
        }))
    }
    /// Horizontal texture coordinate, increasing to the right.
    pub fn u() -> Self {
        Self::new(Op::Axis(0), [])
    }

    /// Vertical texture coordinate, increasing down the image.
    pub fn v() -> Self {
        Self::new(Op::Axis(1), [])
    }

    /// Distance from a point in UV space, useful for circular masks.
    pub fn radius(center: Vec2) -> Self {
        Self::new(Op::Radius(center), [])
    }

    /// Tileable fractal gradient noise. Each octave doubles the frequency
    /// and halves the amplitude. The two axes may have different periods.
    pub fn noise(cells: [u32; 2], octaves: u8, seed: u32) -> Self {
        Self::new(Op::Noise(cells, octaves, seed), [])
    }
    /// Periodic cellular field, with one jittered site per lattice cell.
    pub fn voronoi(cells: [u32; 2], seed: u32, mode: Voronoi) -> Self {
        Self::new(Op::Voronoi(cells, seed, mode), [])
    }
    /// Cosine bands in cycles per UV tile. Integer frequencies tile seamlessly.
    /// The phase input (cycles) may be a constant or another signal.
    pub fn wave(cycles: Vec2, phase: impl Into<Self>) -> Self {
        Self::new(Op::Wave(cycles), [phase.into()])
    }
    /// Concentric tool marks in cycles per unit UV radius.
    pub fn rings(center: Vec2, cycles: f32, phase: impl Into<Self>) -> Self {
        Self::new(Op::Rings(center, cycles), [phase.into()])
    }
    /// Interpolate strictly ascending color stops in linear light.
    #[must_use]
    pub fn ramp(&self, stops: impl IntoIterator<Item = (f32, Vec3)>) -> Self {
        Self::new(Op::Ramp(stops.into_iter().collect()), [self.clone()])
    }
    /// A soft mask between two ascending thresholds.
    #[must_use]
    pub fn smoothstep(&self, low: f32, high: f32) -> Self {
        Self::new(Op::Smoothstep(low, high), [self.clone()])
    }
    /// Blend from a to b with this signal as the mask, clamped to 0..1.
    #[must_use]
    pub fn mix(&self, a: impl Into<Self>, b: impl Into<Self>) -> Self {
        Self::new(Op::Mix, [self.clone(), a.into(), b.into()])
    }
}

impl From<Vec3> for Signal {
    fn from(value: Vec3) -> Self {
        Self::new(Op::Constant(value), [])
    }
}
impl From<f32> for Signal {
    fn from(value: f32) -> Self {
        Vec3::splat(value).into()
    }
}
impl From<&Signal> for Signal {
    fn from(value: &Signal) -> Self {
        value.clone()
    }
}
impl<T: Into<Self>> Add<T> for Signal {
    type Output = Self;
    fn add(self, rhs: T) -> Self {
        Self::new(Op::Add, [self, rhs.into()])
    }
}
impl<T: Into<Self>> Mul<T> for Signal {
    type Output = Self;
    fn mul(self, rhs: T) -> Self {
        Self::new(Op::Multiply, [self, rhs.into()])
    }
}

/// Convert a scalar field to a tangent-space normal using central differences.
#[derive(Debug, Clone)]
pub struct Bump {
    pub height: Signal,
    /// Height in UV units, independent of bake resolution. Negate to engrave.
    pub strength: f32,
}

/// Independent map outputs. Absent channels retain their material factors.
/// Values are clamped to `[0,1]` before storage. Use the material's emission
/// multiplier for bright sources.
#[derive(Clone, Debug, Default)]
pub struct MaterialGraph {
    pub base_color: Option<Signal>,
    pub roughness: Option<Signal>,
    pub metallic: Option<Signal>,
    pub emission: Option<Signal>,
    pub transmission: Option<Signal>,
    pub normal: Option<Bump>,
}

impl MaterialGraph {
    /// Set exactly the mapped factors to one so they reproduce the graph's
    /// values. Other channels retain [Material::default].
    pub fn neutral_factors(&self) -> Material {
        let mut m = Material::default();
        if self.base_color.is_some() {
            m.albedo = Vec3::ONE;
        }
        if self.roughness.is_some() {
            m.roughness = 1.;
        }
        if self.metallic.is_some() {
            m.metallic = 1.;
        }
        if self.emission.is_some() {
            m.emission = Vec3::ONE;
        }
        if self.transmission.is_some() {
            m.transmission = 1.;
        }
        m
    }
}

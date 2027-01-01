//! Typed graph builders. No evaluation occurs until the graph is bound.

use super::{
    FloatTexture, Op, Signal, Voronoi, Weave,
    field::Field,
    input::{Driver, Value},
};
use crate::{animation::Channel, texture::TextureMap};
use glam::{Vec2, Vec3};
use std::{
    marker::PhantomData,
    ops::{Add, Mul, Sub},
    sync::Arc,
    time::Duration,
};

/// A shared connection carrying a scalar, a color, or a coordinate pair.
/// Convert to [Signal] at a material output with `.into()`.
///
/// ```compile_fail
/// use ironshot::nodes::{Color, Uv};
/// use ironshot::glam::Vec3;
/// let invalid = Uv::mesh() + Color::from(Vec3::X);
/// ```
#[derive(Debug, Clone)]
#[must_use = "connect the socket to an output or another node"]
pub struct Socket<T>(Signal, PhantomData<T>);

pub type Scalar = Socket<f32>;
pub type Color = Socket<Vec3>;
pub type Uv = Socket<Vec2>;

impl<T> Socket<T> {
    pub(super) fn from_signal(signal: Signal) -> Self {
        Self(signal, PhantomData)
    }

    fn op<const N: usize>(math: Math, inputs: [Signal; N]) -> Self {
        Self::from_signal(Signal::new(Op::Math(math), inputs))
    }

    fn driver(driver: Driver) -> Self {
        Self::from_signal(Signal::new(Op::Uniform(driver), []))
    }

    /// Multiply every component by a scalar signal.
    pub fn scale(&self, factor: impl Into<Scalar>) -> Self {
        Self::from_signal(self.0.clone() * factor.into().0)
    }

    /// Blend between two signals of the same type.
    pub fn lerp(&self, other: impl Into<Self>, factor: impl Into<Scalar>) -> Self {
        Self::from_signal(factor.into().0.mix(&self.0, other.into().0))
    }
}

impl<T> From<Socket<T>> for Signal {
    fn from(value: Socket<T>) -> Self {
        value.0
    }
}
impl<T> From<&Socket<T>> for Signal {
    fn from(value: &Socket<T>) -> Self {
        value.0.clone()
    }
}
impl<T> From<&Socket<T>> for Socket<T> {
    fn from(value: &Socket<T>) -> Self {
        Self::from_signal(value.0.clone())
    }
}
impl From<f32> for Scalar {
    fn from(value: f32) -> Self {
        Self::from_signal(value.into())
    }
}
impl From<Vec2> for Uv {
    fn from(value: Vec2) -> Self {
        Self::from_signal(value.extend(0.).into())
    }
}
impl From<Vec3> for Color {
    fn from(value: Vec3) -> Self {
        Self::from_signal(value.into())
    }
}
impl<T, R: Into<Self>> Add<R> for Socket<T> {
    type Output = Self;
    fn add(self, rhs: R) -> Self {
        Self::from_signal(self.0 + rhs.into().0)
    }
}
impl<T, R: Into<Self>> Sub<R> for Socket<T> {
    type Output = Self;
    fn sub(self, rhs: R) -> Self {
        Self::op(Math::Subtract, [self.0, rhs.into().0])
    }
}
impl<T, R: Into<Self>> Mul<R> for Socket<T> {
    type Output = Self;
    fn mul(self, rhs: R) -> Self {
        Self::from_signal(self.0 * rhs.into().0)
    }
}

/// Outputs from a single fabric evaluation, reusable across PBR maps.
#[derive(Debug, Clone)]
pub struct WeaveOutputs {
    pub height: Scalar,
    /// One for warp, zero for weft and one half between the yarns.
    pub warp: Scalar,
    pub occlusion: Scalar,
}

impl Uv {
    /// Mesh texture coordinates. The origin is at the top left.
    pub fn mesh() -> Self {
        Self::combine(
            Scalar::from_signal(Signal::u()),
            Scalar::from_signal(Signal::v()),
        )
    }

    pub fn combine(u: impl Into<Scalar>, v: impl Into<Scalar>) -> Self {
        Self::op(Math::Pair, [u.into().0, v.into().0])
    }

    pub fn u(&self) -> Scalar {
        Scalar::red_channel(&self.0)
    }
    pub fn v(&self) -> Scalar {
        Scalar::op(Math::Channel(1), [self.into()])
    }
    pub fn length(&self) -> Scalar {
        Scalar::op(Math::Length, [self.into()])
    }
    /// Polar angle in radians from the positive U axis.
    pub fn angle(&self) -> Scalar {
        Scalar::op(Math::Angle, [self.into()])
    }

    /// Rotate about the origin in radians. Subtract the desired center first.
    pub fn rotate(&self, angle: impl Into<Scalar>) -> Self {
        Self::op(Math::Rotate, [self.into(), angle.into().0])
    }

    fn sample(&self, field: Field) -> Signal {
        Signal::new(Op::Mapped(field), [self.into()])
    }

    pub fn noise(&self, cells: [u32; 2], octaves: u8, seed: u32) -> Scalar {
        Scalar::from_signal(self.sample(Field::Noise(cells, octaves, seed)))
    }
    /// Periodic cosine bands after any UV mapping. Phase is in turns.
    pub fn wave(&self, cycles: Vec2, phase: impl Into<Scalar>) -> Scalar {
        let v = self.u() * cycles.x + self.v() * cycles.y + phase.into();
        (v * std::f32::consts::TAU).cos() * (-0.5) + 0.5
    }

    /// Concentric bands about the mapped origin.
    pub fn rings(&self, cycles: impl Into<Scalar>, phase: impl Into<Scalar>) -> Scalar {
        let v = self.length() * cycles.into() + phase.into();
        (v * std::f32::consts::TAU).cos() * (-0.5) + 0.5
    }
    pub fn voronoi(&self, cells: [u32; 2], seed: u32, mode: Voronoi) -> Scalar {
        Scalar::from_signal(self.sample(Field::Cells(cells, seed, mode)))
    }
    pub fn checker(&self, cells: [u32; 2]) -> Scalar {
        Scalar::from_signal(self.sample(Field::Checker(cells)))
    }
    /// Staggered rows with a mortar width given as a fraction of cell size.
    pub fn brick(&self, cells: [u32; 2], mortar: f32) -> Scalar {
        Scalar::from_signal(self.sample(Field::Brick(cells, mortar)))
    }
    pub fn weave(&self, cells: [u32; 2], style: Weave, width: f32) -> WeaveOutputs {
        let data = Color::from_signal(self.sample(Field::Textile(cells, style, width)));
        WeaveOutputs {
            height: data.red(),
            warp: data.green(),
            occlusion: data.blue(),
        }
    }
    /// Sample an unclamped intermediate bake.
    pub fn float_image(&self, map: FloatTexture) -> Color {
        Color::from_signal(self.sample(Field::Float(map)))
    }
    /// Decode an sRGB texture, respecting its transform and sampler.
    pub fn image(&self, map: TextureMap) -> Color {
        Color::from_signal(self.sample(Field::Image(map, true)))
    }
    /// Read texture channels without an sRGB transfer curve.
    pub fn data(&self, map: TextureMap) -> Color {
        Color::from_signal(self.sample(Field::Image(map, false)))
    }
}

impl Scalar {
    pub(super) fn red_channel(value: &Signal) -> Self {
        Self::op(Math::Channel(0), [value.clone()])
    }
    /// Absolute time in seconds. Prefer [Self::phase] for seamless loops.
    pub fn seconds() -> Self {
        Self::driver(Driver::Seconds)
    }
    /// Fraction of the current period. Zero period is a compile error.
    pub fn phase(period: Duration) -> Self {
        Self::driver(Driver::Phase(period))
    }
    pub fn driven(track: Channel<f32>) -> Self {
        Self::driver(Driver::Scalar(track))
    }
    pub fn parameter(name: impl Into<Arc<str>>, fallback: f32) -> Self {
        Self::driver(Driver::Parameter(name.into(), Value::Scalar(fallback)))
    }
    pub fn sin(&self) -> Self {
        Self::op(Math::Sin, [self.into()])
    }
    pub fn cos(&self) -> Self {
        Self::op(Math::Cos, [self.into()])
    }
    pub fn abs(&self) -> Self {
        Self::op(Math::Abs, [self.into()])
    }
    pub fn floor(&self) -> Self {
        Self::op(Math::Floor, [self.into()])
    }
    /// Fractional part in [0,1), including for negative inputs.
    pub fn fract(&self) -> Self {
        Self::op(Math::Fract, [self.into()])
    }
    pub fn min(&self, b: impl Into<Self>) -> Self {
        Self::op(Math::Min, [self.into(), b.into().0])
    }
    pub fn max(&self, b: impl Into<Self>) -> Self {
        Self::op(Math::Max, [self.into(), b.into().0])
    }
    pub fn power(&self, exponent: impl Into<Self>) -> Self {
        Self::op(Math::Power, [self.into(), exponent.into().0])
    }
    /// Quotient with a zero result for a zero denominator.
    pub fn divide(&self, denominator: impl Into<Self>) -> Self {
        Self::op(Math::Divide, [self.into(), denominator.into().0])
    }
    pub fn clamp(&self, low: f32, high: f32) -> Self {
        Self::op(Math::Clamp(low, high), [self.into()])
    }
    /// Linear remapping with extrapolation. Reversed intervals are allowed.
    pub fn remap(&self, from: [f32; 2], to: [f32; 2]) -> Self {
        Self::op(Math::Remap(from, to), [self.into()])
    }
    pub fn smoothstep(&self, low: f32, high: f32) -> Self {
        Self::from_signal(self.0.smoothstep(low, high))
    }
    pub fn ramp(&self, stops: impl IntoIterator<Item = (f32, Vec3)>) -> Color {
        Color::from_signal(self.0.ramp(stops))
    }
}

impl Color {
    pub fn rgb(r: impl Into<Scalar>, g: impl Into<Scalar>, b: impl Into<Scalar>) -> Self {
        Self::op(Math::Rgb, [r.into().0, g.into().0, b.into().0])
    }
    pub fn driven(track: Channel<Vec3>) -> Self {
        Self::driver(Driver::Color(track))
    }
    pub fn parameter(name: impl Into<Arc<str>>, fallback: Vec3) -> Self {
        Self::driver(Driver::Parameter(name.into(), Value::Color(fallback)))
    }
    pub fn red(&self) -> Scalar {
        Scalar::red_channel(&self.0)
    }
    pub fn green(&self) -> Scalar {
        Scalar::op(Math::Channel(1), [self.into()])
    }
    pub fn blue(&self) -> Scalar {
        Scalar::op(Math::Channel(2), [self.into()])
    }
    pub fn luminance(&self) -> Scalar {
        Scalar::op(Math::Luma, [self.into()])
    }
    pub fn screen(&self, overlay: impl Into<Self>) -> Self {
        Self::op(Math::Screen, [self.into(), overlay.into().0])
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Math {
    Subtract,
    Pair,
    Rgb,
    Channel(usize),
    Length,
    Angle,
    Rotate,
    Luma,
    Screen,
    Sin,
    Cos,
    Abs,
    Floor,
    Fract,
    Min,
    Max,
    Power,
    Divide,
    Clamp(f32, f32),
    Remap([f32; 2], [f32; 2]),
}

impl Math {
    pub(super) fn valid(self) -> bool {
        match self {
            Self::Clamp(a, b) => a.is_finite() && b.is_finite() && a <= b,
            Self::Remap([a, b], [c, d]) => a != b && [a, b, c, d].into_iter().all(f32::is_finite),
            _ => true,
        }
    }
    pub(super) fn eval(self, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
        use Math::*;
        Vec3::splat(match self {
            Subtract => return a - b,
            Pair => return Vec3::new(a.x, b.x, 0.),
            Rgb => return Vec3::new(a.x, b.x, c.x),
            Rotate => return Vec2::from_angle(b.x).rotate(a.truncate()).extend(0.),
            Screen => return Vec3::ONE - (Vec3::ONE - a) * (Vec3::ONE - b),
            Channel(i) => a[i],
            Length => a.truncate().length(),
            Angle => a.y.atan2(a.x),
            Luma => a.dot(Vec3::new(0.2126, 0.7152, 0.0722)),
            Sin => a.x.sin(),
            Cos => a.x.cos(),
            Abs => a.x.abs(),
            Floor => a.x.floor(),
            Fract => a.x - a.x.floor(),
            Min => a.x.min(b.x),
            Max => a.x.max(b.x),
            Power => a.x.powf(b.x),
            Divide => {
                if b.x == 0. {
                    0.
                } else {
                    a.x / b.x
                }
            }
            Clamp(lo, hi) => a.x.clamp(lo, hi),
            Remap([lo, hi], [u, v]) => u + (v - u) * (a.x - lo) / (hi - lo),
        })
    }
}

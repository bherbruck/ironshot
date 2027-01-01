//! Portable, linear-light Blender material programs.
//!
//! [`Graph::from_json`] verifies a topologically ordered set of socket links.
//! [`Graph::sample`] evaluates it directly at Blender UV coordinates (V up).
//! [`Graph::bake`] produces maps for the regular glTF rendering paths (V down).
//! A graph starts at time zero. Use [`Graph::at`] to resolve animated
//! parameters before sampling or baking a different frame.
mod animation;
mod bake;
mod color;
mod math;
mod noise;
mod parse;
mod pattern;
#[cfg(test)]
mod tests;

use crate::Material;
use glam::{Vec2, Vec3, Vec4};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error)]
#[error("{0}")]
pub struct ShaderError(String);
impl ShaderError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}
impl From<crate::texture::TextureError> for ShaderError {
    fn from(e: crate::texture::TextureError) -> Self {
        Self::new(e.to_string())
    }
}

#[derive(Clone, Copy)]
enum Socket {
    Value(Vec4),
    Link(usize),
}
impl Socket {
    fn get(self, registers: &[Vec4]) -> Vec4 {
        match self {
            Self::Link(i) => registers[i],
            Self::Value(v) => v,
        }
    }
    fn linked(self) -> bool {
        matches!(self, Self::Link(_))
    }
}
#[derive(Clone)]
enum Op {
    Value(Socket),
    Uv,
    Scalar(String, [Socket; 3], bool),
    Vector(String, [Socket; 4]),
    Mapping(String, [Socket; 4]),
    Noise([Socket; 6], bool),
    Mix(String, [Socket; 3], bool, bool),
    Ramp(Socket, Arc<color::Ramp>),
    Separate(Socket, usize),
    Combine([Socket; 3]),
    Luminance(Socket),
    Hue([Socket; 5]),
    Checker([Socket; 4], bool),
    Gradient(String, Socket),
    Image(Socket, pattern::Image),
    NormalMap(Socket, Socket),
    Bump([Socket; 3], bool),
    MapRange(String, [Socket; 6], bool),
}
#[derive(Clone)]
struct Outputs {
    base_color: Socket,
    alpha: Socket,
    metallic: Socket,
    roughness: Socket,
    emission: Socket,
    emission_strength: Socket,
    transmission: Socket,
    normal: Socket,
}
/// Validated, immutable material graph, usable without a Blender runtime.
#[derive(Clone)]
pub struct Graph {
    size: [u32; 2],
    material: Material,
    rotation: Option<f32>,
    nodes: Vec<Op>,
    outputs: Outputs,
    cost: u64,
    image_pixels: usize,
    animation: Option<Arc<animation::Animation>>,
}

impl Op {
    fn run(&self, uv: Vec2, r: &[Vec4]) -> Vec4 {
        let v = |s: Socket| s.get(r).truncate();
        let f = |s: Socket| s.get(r).x;
        let scalar = |x: f32| Vec3::splat(x).extend(1.);
        let clamp = |x: f32, enabled: bool| if enabled { x.clamp(0., 1.) } else { x };
        // Operation and channel names were checked at parse time.
        match self {
            Self::Uv => uv.extend(0.).extend(1.),
            Self::Value(s) => s.get(r),
            Self::Scalar(kind, s, limit) => {
                let [a, b, c] = s.map(f);
                scalar(clamp(math::scalar(kind, a, b, c).unwrap(), *limit))
            }
            Self::Vector(kind, [a, b, c, scale]) => {
                math::vector(kind, v(*a), v(*b), v(*c), f(*scale))
                    .unwrap()
                    .extend(1.)
            }
            Self::Mapping(kind, s) => {
                let [p, x, y, z] = s.map(v);
                math::mapping(kind, p, x, y, z).unwrap().extend(1.)
            }
            Self::Noise([p, scale, detail, roughness, lacunarity, distortion], normalize) => {
                noise::noise(
                    v(*p),
                    f(*scale),
                    f(*detail),
                    f(*roughness),
                    f(*lacunarity),
                    f(*distortion),
                    *normalize,
                )
                .extend(1.)
            }
            Self::Mix(kind, [factor, a, b], limit, limit_factor) => {
                let rgb = color::mix(kind, clamp(f(*factor), *limit_factor), v(*a), v(*b)).unwrap();
                (if *limit {
                    rgb.clamp(Vec3::ZERO, Vec3::ONE)
                } else {
                    rgb
                })
                .extend(a.get(r).w)
            }
            Self::Ramp(s, ramp) => ramp.sample(f(*s)),
            Self::Separate(s, i) => scalar(s.get(r)[*i]),
            Self::Combine(s) => Vec3::from_array(s.map(f)).extend(1.),
            Self::Luminance(s) => scalar(v(*s).dot(Vec3::new(0.2126, 0.7152, 0.0722))),
            Self::Hue([s, h, sat, value, fac]) => {
                color::hue_saturation(v(*s), f(*h), f(*sat), f(*value), f(*fac)).extend(s.get(r).w)
            }
            Self::Checker([p, scale, a, b], mask) => {
                let hit = pattern::checker(v(*p), f(*scale));
                if *mask {
                    scalar(f32::from(hit))
                } else {
                    (if hit { *a } else { *b }).get(r)
                }
            }
            Self::Gradient(kind, p) => scalar(pattern::gradient(kind, v(*p)).unwrap()),
            Self::Image(p, image) => image.sample(v(*p)),
            Self::NormalMap(s, strength) => {
                let n = 2. * v(*s) - Vec3::ONE;
                let weight = f(*strength).max(0.);
                (Vec3::Z.lerp(n, weight))
                    .try_normalize()
                    .unwrap_or(Vec3::Z)
                    .extend(1.)
            }
            Self::Bump(s, invert) => {
                let [height, strength, distance] = s.map(f);
                Vec4::new(
                    height,
                    strength.clamp(0., 1.),
                    if *invert { -distance } else { distance },
                    1.,
                )
            }
            Self::MapRange(kind, s, limit) => {
                let [x, a, b, c, d, steps] = s.map(f);
                scalar(pattern::map_range(x, [a, b], [c, d], kind, steps, *limit).unwrap())
            }
        }
    }
}

/// Connected Principled inputs at one UV point. RGB channels are linear.
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub base_color: Vec3,
    pub alpha: f32,
    pub metallic: f32,
    pub roughness: f32,
    /// Radiance including the strength input. Can be greater than one.
    pub emission: Vec3,
    pub transmission: f32,
    /// Signed tangent-space normal.
    pub normal: Vec3,
    /// Height, strength and signed distance. A bake resolves the height gradient.
    pub bump: Option<[f32; 3]>,
}
impl Graph {
    /// Bake resolution in texels.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    /// Weighted work estimate including all texels.
    pub fn cost(&self) -> u64 {
        self.cost
    }
    /// Decoded source image texels.
    pub fn image_pixels(&self) -> usize {
        self.image_pixels
    }
    fn may_map_normals(&self) -> bool {
        !matches!(self.outputs.normal, Socket::Value(n) if n.truncate() == Vec3::Z)
            || self.animation.as_ref().is_some_and(|a| a.animates_normal)
    }
    /// Whether a bake may require mesh UVs, including animated parameters
    /// and tangent-space normal maps that are uniform in the current pose.
    pub fn uses_uv(&self) -> bool {
        self.may_map_normals() || self.nodes.iter().any(|op| matches!(op, Op::Uv))
    }
    /// Conservative upper bound on the number of output texture maps.
    pub fn max_maps(&self) -> usize {
        let s = &self.outputs;
        [
            s.base_color.linked() || s.alpha.linked(),
            s.metallic.linked() || s.roughness.linked(),
            s.emission.linked() || s.emission_strength.linked(),
            self.may_map_normals(),
            s.transmission.linked(),
        ]
        .into_iter()
        .filter(|v| *v)
        .count()
    }
    /// Rotation of the anisotropic highlight in radians.
    pub fn rotation(&self) -> Option<f32> {
        self.rotation
    }
    /// Evaluate the program without quantizing or creating maps.
    pub fn sample(&self, uv: Vec2) -> Result<Sample, ShaderError> {
        self.sample_into(uv, &mut Vec::with_capacity(self.nodes.len()))
    }
    fn sample_into(&self, uv: Vec2, scratch: &mut Vec<Vec4>) -> Result<Sample, ShaderError> {
        if !uv.is_finite() {
            return Err(ShaderError::new("non-finite UV"));
        }
        scratch.clear();
        for (index, op) in self.nodes.iter().enumerate() {
            let value = op.run(uv, scratch);
            if !value.is_finite() {
                return Err(ShaderError::new(format!(
                    "non-finite result at node {index}"
                )));
            }
            scratch.push(value);
        }
        let out = &self.outputs;
        let rgb = |s: Socket| s.get(scratch).truncate();
        let unit = |s: Socket| s.get(scratch).x.clamp(0., 1.);
        let is_bump = matches!(out.normal,Socket::Link(i) if matches!(self.nodes[i],Op::Bump(..)));
        let normal = rgb(out.normal);
        let emission =
            rgb(out.emission).max(Vec3::ZERO) * out.emission_strength.get(scratch).x.max(0.);
        if !emission.is_finite() {
            return Err(ShaderError::new("emission exceeds finite range"));
        }
        Ok(Sample {
            base_color: rgb(out.base_color).clamp(Vec3::ZERO, Vec3::ONE),
            alpha: unit(out.alpha),
            metallic: unit(out.metallic),
            roughness: unit(out.roughness),
            emission,
            transmission: unit(out.transmission),
            normal: if is_bump {
                Vec3::Z
            } else {
                normal.try_normalize().unwrap_or(Vec3::Z)
            },
            bump: is_bump.then(|| normal.to_array()),
        })
    }
}

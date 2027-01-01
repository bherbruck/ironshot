//! Decode the versioned material format without cloning embedded image data.
use super::{Graph, Op, Outputs, ShaderError, Socket, animation::Animation, color, math, pattern};
use crate::Material;
use glam::{Vec3, Vec4};
use serde_json::Value;
use std::{collections::BTreeMap, f32::consts::TAU};

type Result<T> = std::result::Result<T, ShaderError>;

pub(super) fn number(value: &Value) -> Result<f32> {
    value
        .as_f64()
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .ok_or_else(|| ShaderError::new("expected a finite number"))
}

pub(super) fn array<const N: usize>(value: &Value) -> Result<&[Value; N]> {
    value
        .as_array()
        .and_then(|v| v.as_slice().try_into().ok())
        .ok_or_else(|| ShaderError::new(format!("expected an array of length {N}")))
}

fn socket(value: &Value, prior: &[Op], normal: bool) -> Result<Socket> {
    let v = match value {
        Value::Object(obj) if obj.len() == 1 => {
            let i = obj
                .get("node")
                .and_then(Value::as_u64)
                .filter(|i| *i < prior.len() as u64)
                .ok_or_else(|| ShaderError::new("expected a link to an earlier node"))?
                as usize;
            if !normal && matches!(prior[i], Op::Bump(..) | Op::NormalMap(..)) {
                return Err(ShaderError::new(
                    "bump and normal_map must feed the normal output directly",
                ));
            }
            return Ok(Socket::Link(i));
        }
        Value::Array(values) => match values.as_slice() {
            [r, g, b] => Vec4::new(number(r)?, number(g)?, number(b)?, 1.0),
            [r, g, b, a] => Vec4::new(number(r)?, number(g)?, number(b)?, number(a)?),
            _ => return Err(ShaderError::new("expected three or four color components")),
        },
        Value::Number(_) => Vec4::splat(number(value)?),
        _ => return Err(ShaderError::new("expected a scalar, color, or node link")),
    };
    Ok(Socket::Value(v))
}

// Consuming keys as we parse keeps the accepted fields next to their defaults.
// A misspelled optional setting cannot silently fall back to its default.
pub(super) struct Fields<'a> {
    entries: BTreeMap<&'a str, &'a Value>,
    prior: &'a [Op],
}

impl<'a> Fields<'a> {
    pub(super) fn new(value: &'a Value, prior: &'a [Op]) -> Result<Self> {
        let object = value
            .as_object()
            .ok_or_else(|| ShaderError::new("expected an object"))?;
        Ok(Self {
            entries: object.iter().map(|(k, v)| (k.as_str(), v)).collect(),
            prior,
        })
    }

    pub(super) fn finish(self) -> Result<()> {
        if let Some(field) = self.entries.keys().next() {
            return Err(ShaderError::new(format!("unknown field '{field}'")));
        }
        Ok(())
    }

    pub(super) fn require(&mut self, key: &str) -> Result<&'a Value> {
        self.entries
            .remove(key)
            .ok_or_else(|| ShaderError::new(format!("missing '{key}'")))
    }

    fn optional<T>(
        &mut self,
        key: &str,
        parse: impl FnOnce(&Value) -> Result<T>,
    ) -> Result<Option<T>> {
        self.entries
            .remove(key)
            .map(parse)
            .transpose()
            .map_err(|err| ShaderError::new(format!("{key}: {err}")))
    }

    pub(super) fn text(&mut self, key: &str, default: &'a str) -> Result<&'a str> {
        match self.entries.remove(key) {
            None => Ok(default),
            Some(v) => v
                .as_str()
                .ok_or_else(|| ShaderError::new(format!("{key}: expected a string"))),
        }
    }

    fn flag(&mut self, key: &str, default: bool) -> Result<bool> {
        Ok(self
            .optional(key, |v| {
                v.as_bool()
                    .ok_or_else(|| ShaderError::new("expected a boolean"))
            })?
            .unwrap_or(default))
    }

    fn input(&mut self, key: &str, default: f32) -> Result<Socket> {
        let prior = self.prior;
        Ok(self
            .optional(key, |v| socket(v, prior, false))?
            .unwrap_or(Socket::Value(Vec4::splat(default))))
    }

    fn ramp(&mut self) -> Result<color::Ramp> {
        let entries = self
            .require("stops")?
            .as_array()
            .ok_or_else(|| ShaderError::new("expected an array of ramp stops"))?;
        let mut stops = Vec::with_capacity(entries.len());
        for entry in entries {
            let [pos, r, g, b, a] = array::<5>(entry)?;
            stops.push((
                number(pos)?,
                Vec4::new(number(r)?, number(g)?, number(b)?, number(a)?),
            ));
        }
        color::Ramp::new(
            stops,
            self.text("interpolation", "LINEAR")?,
            self.text("mode", "RGB")?,
            self.text("hue", "NEAR")?,
        )
        .ok_or_else(|| ShaderError::new("invalid ramp stops, interpolation, color mode or hue"))
    }

    fn node(mut self) -> Result<Op> {
        let op = self.text("op", "")?;
        let unsupported =
            |key: &str| ShaderError::new(format!("unsupported {op} operation '{key}'"));
        let zero = Vec3::ZERO;
        let one = Vec3::ONE;
        let node = match op {
            "uv" => Op::Uv,
            "value" => Op::Value(self.input("value", 0.)?),
            "math" => {
                let key = self.text("operation", "")?;
                math::scalar(key, 1., 1., 1.).ok_or_else(|| unsupported(key))?;
                Op::Scalar(
                    key.into(),
                    [
                        self.input("a", 0.)?,
                        self.input("b", 0.)?,
                        self.input("c", 0.)?,
                    ],
                    self.flag("clamp", false)?,
                )
            }
            "vector" => {
                let key = self.text("operation", "")?;
                math::vector(key, one, one, one, 1.).ok_or_else(|| unsupported(key))?;
                Op::Vector(
                    key.into(),
                    [
                        self.input("a", 0.)?,
                        self.input("b", 0.)?,
                        self.input("c", 0.)?,
                        self.input("scale", 1.)?,
                    ],
                )
            }
            "mapping" => {
                let key = self.text("kind", "POINT")?;
                math::mapping(key, zero, zero, zero, one).ok_or_else(|| unsupported(key))?;
                Op::Mapping(
                    key.into(),
                    [
                        self.input("vector", 0.)?,
                        self.input("location", 0.)?,
                        self.input("rotation", 0.)?,
                        self.input("scale", 1.)?,
                    ],
                )
            }
            "noise" => Op::Noise(
                [
                    self.input("vector", 0.)?,
                    self.input("scale", 5.)?,
                    self.input("detail", 2.)?,
                    self.input("roughness", 0.5)?,
                    self.input("lacunarity", 2.)?,
                    self.input("distortion", 0.)?,
                ],
                self.flag("normalize", true)?,
            ),
            "mix" => {
                let key = self.text("mode", "MIX")?;
                color::mix(key, 0.5, zero, one).ok_or_else(|| unsupported(key))?;
                Op::Mix(
                    key.into(),
                    [
                        self.input("factor", 0.5)?,
                        self.input("a", 0.)?,
                        self.input("b", 1.)?,
                    ],
                    self.flag("clamp", false)?,
                    self.flag("clamp_factor", true)?,
                )
            }
            "ramp" => Op::Ramp(self.input("factor", 0.5)?, self.ramp()?.into()),
            "separate" => {
                let index = self
                    .require("channel")?
                    .as_u64()
                    .filter(|i| *i <= 3)
                    .ok_or_else(|| ShaderError::new("channel must be an integer in 0..=3"))?;
                Op::Separate(self.input("value", 0.)?, index as usize)
            }
            "combine" => Op::Combine([
                self.input("x", 0.)?,
                self.input("y", 0.)?,
                self.input("z", 0.)?,
            ]),
            "luminance" => Op::Luminance(self.input("color", 0.)?),
            "hue" => Op::Hue([
                self.input("color", 0.)?,
                self.input("hue", 0.5)?,
                self.input("saturation", 1.)?,
                self.input("value", 1.)?,
                self.input("factor", 1.)?,
            ]),
            "checker" => Op::Checker(
                [
                    self.input("vector", 0.)?,
                    self.input("scale", 5.)?,
                    self.input("a", 0.8)?,
                    self.input("b", 0.2)?,
                ],
                self.flag("mask", false)?,
            ),
            "gradient" => {
                let key = self.text("kind", "LINEAR")?;
                pattern::gradient(key, zero).ok_or_else(|| unsupported(key))?;
                Op::Gradient(key.into(), self.input("vector", 0.)?)
            }
            "image" => Op::Image(
                self.input("vector", 0.)?,
                pattern::Image::new(
                    self.text("data", "")?,
                    self.text("space", "SRGB")?,
                    self.text("extension", "REPEAT")?,
                    self.text("interpolation", "Linear")?,
                )?,
            ),
            "normal_map" => Op::NormalMap(self.input("color", 0.5)?, self.input("strength", 1.)?),
            "bump" => Op::Bump(
                [
                    self.input("height", 0.)?,
                    self.input("strength", 1.)?,
                    self.input("distance", 1.)?,
                ],
                self.flag("invert", false)?,
            ),
            "map_range" => {
                let key = self.text("kind", "LINEAR")?;
                pattern::map_range(0., [0., 1.], [0., 1.], key, 4., true)
                    .ok_or_else(|| unsupported(key))?;
                Op::MapRange(
                    key.into(),
                    [
                        self.input("value", 0.)?,
                        self.input("from_min", 0.)?,
                        self.input("from_max", 1.)?,
                        self.input("to_min", 0.)?,
                        self.input("to_max", 1.)?,
                        self.input("steps", 4.)?,
                    ],
                    self.flag("clamp", true)?,
                )
            }
            _ => return Err(ShaderError::new(format!("unsupported node op '{op}'"))),
        };
        self.finish()?;
        Ok(node)
    }

    fn outputs(mut self) -> Result<(Outputs, Material, Option<f32>)> {
        let material = Material {
            base_ior: self.optional("ior", number)?.unwrap_or(1.5),
            clearcoat: self.optional("coat", number)?.unwrap_or(0.),
            coat_roughness: self.optional("coat_roughness", number)?.unwrap_or(0.03),
            coat_ior: self.optional("coat_ior", number)?.unwrap_or(1.5),
            anisotropy: self.optional("anisotropy", number)?.unwrap_or(0.),
            ..Material::default()
        };
        let rotation = self
            .optional("anisotropy_rotation", number)?
            .map(|turns| turns * TAU);
        if !material.is_valid() || rotation.is_some_and(|angle| !angle.is_finite()) {
            return Err(ShaderError::new("invalid IOR, coat or anisotropy settings"));
        }
        let prior = self.prior;
        let outputs = Outputs {
            base_color: self.input("base_color", 0.8)?,
            alpha: self.input("alpha", 1.)?,
            metallic: self.input("metallic", 0.)?,
            roughness: self.input("roughness", 0.5)?,
            emission: self.input("emission", 0.)?,
            emission_strength: self.input("emission_strength", 1.)?,
            transmission: self.input("transmission", 0.)?,
            normal: self
                .optional("normal", |v| socket(v, prior, true))?
                .unwrap_or(Socket::Value(Vec4::Z)),
        };
        self.finish()?;
        for (index, node) in prior.iter().enumerate() {
            if matches!(node, Op::Bump(..) | Op::NormalMap(..))
                && !matches!(outputs.normal,Socket::Link(i) if i == index)
            {
                return Err(ShaderError::new(format!(
                    "node {index} must feed the normal output directly"
                )));
            }
        }
        Ok((outputs, material, rotation))
    }
}

impl Graph {
    // Recompile just the animated nodes, using the same socket ordering and
    // defaults as the original program. Decoded texture storage stays shared.
    pub(super) fn rebind(&mut self, index: Option<usize>, fields: &Value) -> Result<()> {
        if let Some(i) = index {
            let (prior, rest) = self.nodes.split_at_mut(i);
            match &mut rest[0] {
                Op::Image(vector, _) => *vector = socket(&fields["vector"], prior, false)?,
                op => *op = Fields::new(fields, prior)?.node()?,
            }
        } else {
            (self.outputs, self.material, self.rotation) =
                Fields::new(fields, &self.nodes)?.outputs()?;
        }
        Ok(())
    }

    /// Validate a version 1 Blender shader graph and decode its embedded images.
    pub fn from_json(value: &Value) -> Result<Self> {
        let mut doc = Fields::new(value, &[])?;
        if doc.require("version")?.as_u64() != Some(1) {
            return Err(ShaderError::new("expected shader version 1"));
        }
        let [width, height] = array::<2>(doc.require("size")?)?;
        let dimension = |v: &Value| {
            v.as_u64()
                .filter(|x| (1..=2048).contains(x))
                .map(|x| x as u32)
                .ok_or_else(|| ShaderError::new("shader size must be 1 to 2048 per axis"))
        };
        let size = [dimension(width)?, dimension(height)?];
        let entries = doc
            .require("nodes")?
            .as_array()
            .filter(|a| a.len() <= 512)
            .ok_or_else(|| ShaderError::new("expected an array of at most 512 shader nodes"))?;
        let empty = Value::Object(Default::default());
        let channels = doc.entries.remove("outputs").unwrap_or(&empty);
        let animation = doc.entries.remove("animation");
        doc.finish()?;

        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let mut cost = 0;
        let mut image_pixels = 0;
        let mut nodes = Vec::with_capacity(entries.len());
        for (i, entry) in entries.iter().enumerate() {
            cost += pixels
                * if entry.get("op").and_then(Value::as_str) == Some("noise") {
                    48
                } else {
                    1
                };
            if cost > 250_000_000 {
                return Err(ShaderError::new(
                    "shader cost exceeds 250000000; reduce bake size or node count",
                ));
            }
            let node = Fields::new(entry, &nodes)
                .and_then(Fields::node)
                .map_err(|err| ShaderError::new(format!("node {i}: {err}")))?;
            if let Op::Image(_, image) = &node {
                image_pixels += image.pixels();
                if image_pixels > 4_194_304 {
                    return Err(ShaderError::new(
                        "embedded images exceed 4194304 pixels combined",
                    ));
                }
            }
            nodes.push(node);
        }
        let (outputs, material, rotation) = Fields::new(channels, &nodes)?.outputs()?;
        let mut graph = Self {
            size,
            material,
            rotation,
            nodes,
            outputs,
            cost,
            image_pixels,
            animation: None,
        };
        if let Some(value) = animation {
            let animation = Animation::new(value, entries, channels)?;
            animation.apply(&mut graph, 0.)?;
            graph.animation = Some(animation.into());
        }
        Ok(graph)
    }
}

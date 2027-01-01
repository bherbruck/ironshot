use super::{FloatTexture, GraphError, Inputs, MaterialGraph, Node, Op, Signal};
use crate::texture::{Texture, TextureMap, TextureSet, Wrap};
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use std::{collections::HashMap, sync::Arc, time::Duration};

/// The regular subpixel grid integrates color in linear light before packing.
#[derive(Clone, Copy, Debug)]
pub struct BakeOptions {
    pub width: u32,
    pub height: u32,
    /// 1–4 per axis. Two means four evaluations per output texel.
    pub samples_per_axis: u8,
    pub wrap: Wrap,
}
impl Default for BakeOptions {
    fn default() -> Self {
        Self {
            width: 512,
            height: 512,
            samples_per_axis: 1,
            wrap: Wrap::Repeat,
        }
    }
}

impl BakeOptions {
    fn validate(self) -> Result<(), GraphError> {
        if !(1..=8192).contains(&self.width)
            || !(1..=8192).contains(&self.height)
            || !(1..=4).contains(&self.samples_per_axis)
        {
            return Err(GraphError::Dimensions);
        }
        Ok(())
    }
}

/// Select one unclamped signal before texture encoding or bump differentiation.
#[derive(Debug, Clone, Copy)]
#[repr(usize)]
pub enum Output {
    BaseColor,
    Roughness,
    Metallic,
    Emission,
    Transmission,
    Height,
}

impl Output {
    fn read(self, value: Vec3) -> Vec3 {
        match self {
            Self::BaseColor | Self::Emission => value,
            _ => Vec3::splat(value.x),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Step<'a> {
    op: &'a Op,
    args: [usize; 3],
    slot: usize,
    uniform: bool,
}

/// Validated evaluation order shared across timestamps.
#[derive(Default, Debug)]
pub struct CompiledGraph<'a> {
    steps: Vec<Step<'a>>,
    outputs: [Option<usize>; 6],
    bump: Option<f32>,
}

/// A bound graph. All uniform values, including curves and their downstream
/// math, are resolved once here and shared across parallel image rows.
#[derive(Debug)]
pub struct Shader<'a> {
    varying: Vec<Step<'a>>,
    registers: Vec<Vec3>,
    outputs: [Option<usize>; 6],
    bump: Option<f32>,
}

impl<'a> CompiledGraph<'a> {
    fn compile(graph: &'a MaterialGraph) -> Result<Self, GraphError> {
        let bump = graph.normal.as_ref().map(|b| b.strength);
        if bump.is_some_and(|v| !v.is_finite() || v.abs() > 1e12) {
            return Err(GraphError::Parameter("invalid bump strength"));
        }
        let mut program = Self {
            bump,
            ..Default::default()
        };
        let mut seen = HashMap::new();
        for (i, output) in [
            graph.base_color.as_ref(),
            graph.roughness.as_ref(),
            graph.metallic.as_ref(),
            graph.emission.as_ref(),
            graph.transmission.as_ref(),
            graph.normal.as_ref().map(|n| &n.height),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(signal) = output {
                program.outputs[i] = Some(program.emit(signal, &mut seen, 0)?);
            }
        }
        Ok(program)
    }

    fn emit(
        &mut self,
        s: &'a Signal,
        seen: &mut HashMap<*const Node, usize>,
        depth: usize,
    ) -> Result<usize, GraphError> {
        if depth >= 256 {
            return Err(GraphError::Depth);
        }
        let key = Arc::as_ptr(&s.0);
        if let Some(&index) = seen.get(&key) {
            return Ok(index);
        }
        let node = &*s.0;
        if !node.op.valid() {
            return Err(GraphError::Parameter(
                "check finite values, positive cell counts, octave count (1–12), and ascending ramp stops",
            ));
        }
        let mut args = [0; 3];
        for (slot, input) in args.iter_mut().zip(node.inputs.iter()) {
            *slot = self.emit(input, seen, depth + 1)?;
        }
        let i = self.steps.len();
        let intrinsic_uv = matches!(
            node.op,
            Op::Axis(_)
                | Op::Radius(_)
                | Op::Noise(..)
                | Op::Voronoi(..)
                | Op::Wave(_)
                | Op::Rings(..)
        );
        let uniform = !intrinsic_uv
            && args[..node.inputs.len()]
                .iter()
                .all(|&j| self.steps[j].uniform);
        self.steps.push(Step {
            op: &node.op,
            args,
            slot: i,
            uniform,
        });
        seen.insert(key, i);
        Ok(i)
    }

    pub fn at(&self, time: Duration) -> Result<Shader<'a>, GraphError> {
        self.bind(&Inputs::at(time))
    }

    pub fn bind(&self, inputs: &Inputs) -> Result<Shader<'a>, GraphError> {
        let mut registers = vec![Vec3::ZERO; self.steps.len()];
        let mut varying = Vec::new();
        for &step in &self.steps {
            if !step.uniform {
                varying.push(step);
                continue;
            }
            let value = match step.op {
                Op::Uniform(driver) => driver.resolve(inputs)?,
                op => op.eval(Vec2::ZERO, &registers, step.args),
            };
            if !value.is_finite() {
                return Err(GraphError::NonFinite(step.slot));
            }
            registers[step.slot] = value;
        }
        Ok(Shader {
            varying,
            registers,
            outputs: self.outputs,
            bump: self.bump,
        })
    }
}

impl Shader<'_> {
    fn run(&self, uv: Vec2, scratch: &mut [Vec3]) -> Result<(), GraphError> {
        for &Step { op, args, slot, .. } in &self.varying {
            let v = op.eval(uv, scratch, args);
            if !v.is_finite() {
                return Err(GraphError::NonFinite(slot));
            }
            scratch[slot] = v;
        }
        Ok(())
    }

    fn sample(&self, uv: Vec2, scratch: &mut [Vec3]) -> Result<[Vec3; 6], GraphError> {
        self.run(uv, scratch)?;
        Ok(self
            .outputs
            .map(|slot| slot.map_or(Vec3::ONE, |i| scratch[i].clamp(Vec3::ZERO, Vec3::ONE))))
    }

    fn output(&self, output: Output) -> Result<usize, GraphError> {
        self.outputs[output as usize]
            .ok_or(GraphError::Parameter("requested output is not connected"))
    }

    /// Inspect a single unencoded connection, replicating scalar channels as RGB.
    pub fn sample_linear(&self, output: Output, uv: Vec2) -> Result<Vec3, GraphError> {
        if !uv.is_finite() {
            return Err(GraphError::Parameter("invalid coordinates"));
        }
        let slot = self.output(output)?;
        let mut registers = self.registers.clone();
        self.run(uv, &mut registers)?;
        Ok(output.read(registers[slot]))
    }

    /// Bake an RGB32F intermediate, retaining signed values and HDR
    /// radiance. The regular renderer uses [Self::bake] for packed maps.
    pub fn bake_linear(
        &self,
        output: Output,
        opts: BakeOptions,
    ) -> Result<FloatTexture, GraphError> {
        opts.validate()?;
        let slot = self.output(output)?;
        let w = opts.width as usize;
        let h = opts.height as usize;
        let mut pixels = vec![Vec3::ZERO; w * h];
        let n = usize::from(opts.samples_per_axis);
        let step = Vec2::new(1. / (w * n) as f32, 1. / (h * n) as f32);
        let weight = 1. / (n * n) as f32;
        pixels.par_chunks_mut(w).enumerate().try_for_each_init(
            || self.registers.clone(),
            |scratch, (y, row)| -> Result<(), GraphError> {
                for (x, pixel) in row.iter_mut().enumerate() {
                    for j in 0..n {
                        for i in 0..n {
                            let uv = Vec2::new((x * n + i) as f32 + 0.5, (y * n + j) as f32 + 0.5)
                                * step;
                            self.run(uv, scratch)?;
                            *pixel += output.read(scratch[slot]) * weight;
                        }
                    }
                }
                Ok(())
            },
        )?;
        FloatTexture::new(opts.width, opts.height, pixels, opts.wrap)
    }
}

fn rgba(value: Vec3) -> [u8; 4] {
    let [r, g, b] = value.to_array().map(|c| (255.0 * c + 0.5) as u8);
    [r, g, b, 255]
}

fn color(value: Vec3) -> [u8; 4] {
    rgba(value.map(|c| {
        if c <= 0.0031308 {
            12.92 * c
        } else {
            1.055 * c.powf(1. / 2.4) - 0.055
        }
    }))
}

fn normals(data: &[f32], opts: BakeOptions, strength: f32) -> Vec<[u8; 4]> {
    let (w, h) = (opts.width as usize, opts.height as usize);
    let adjacent = |i: usize, n: usize| {
        if opts.wrap == Wrap::Repeat {
            ((i + n - 1) % n, (i + 1) % n)
        } else {
            (i.saturating_sub(1), (i + 1).min(n - 1))
        }
    };
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let (left, right) = adjacent(x, w);
            let (up, down) = adjacent(y, h);
            let dx = (data[y * w + right] - data[y * w + left]) * 0.5 * w as f32;
            let dy = (data[down * w + x] - data[up * w + x]) * 0.5 * h as f32;
            let n = Vec3::new(-strength * dx, -strength * dy, 1.0).normalize();
            rgba(0.5 * n + Vec3::splat(0.5))
        })
        .collect()
}

impl MaterialGraph {
    pub fn compile(&self) -> Result<CompiledGraph<'_>, GraphError> {
        CompiledGraph::compile(self)
    }
    /// Bake one sample per texel with repeating edges.
    pub fn bake(&self, width: u32, height: u32) -> Result<TextureSet, GraphError> {
        self.bake_with(BakeOptions {
            width,
            height,
            ..Default::default()
        })
    }

    pub fn bake_with(&self, options: BakeOptions) -> Result<TextureSet, GraphError> {
        self.bake_at(options, Duration::ZERO)
    }
    pub fn bake_at(&self, options: BakeOptions, time: Duration) -> Result<TextureSet, GraphError> {
        self.compile()?.at(time)?.bake(options)
    }
}

impl Shader<'_> {
    pub fn bake(&self, options: BakeOptions) -> Result<TextureSet, GraphError> {
        let BakeOptions {
            width,
            height,
            samples_per_axis,
            wrap,
        } = options;
        options.validate()?;
        if self.registers.is_empty() {
            return Ok(TextureSet::default());
        }
        let (w, h) = (width as usize, height as usize);
        let [base, rough, metal, emit, through, bump] = self.outputs.map(|v| v.is_some());
        // One placeholder per row for absent planes keeps the parallel zip
        // rectangular, without allocating a full image for unused channels.
        let size = |active: bool| if active { w * h } else { h };
        let bytes = |active| vec![[0u8; 4]; size(active)];
        let mut albedo = bytes(base);
        let mut metallic_roughness = bytes(rough || metal);
        let mut emission = bytes(emit);
        let mut transmission = bytes(through);
        let mut heights = vec![0.0; size(bump)];
        let n = usize::from(samples_per_axis);
        let step = Vec2::new(1. / (w * n) as f32, 1. / (h * n) as f32);
        let weight = 1. / (n * n) as f32;
        (
            albedo.par_chunks_mut(size(base) / h),
            metallic_roughness.par_chunks_mut(size(rough || metal) / h),
            emission.par_chunks_mut(size(emit) / h),
            transmission.par_chunks_mut(size(through) / h),
            heights.par_chunks_mut(size(bump) / h),
        )
            .into_par_iter()
            .enumerate()
            .try_for_each_init(
                || self.registers.clone(),
                |scratch, (y, (a, m, e, t, z))| -> Result<(), GraphError> {
                    for x in 0..w {
                        let mut sum = [Vec3::ZERO; 6];
                        for j in 0..n {
                            for i in 0..n {
                                let uv =
                                    Vec2::new((x * n + i) as f32 + 0.5, (y * n + j) as f32 + 0.5)
                                        * step;
                                let values = self.sample(uv, scratch)?;
                                for (acc, v) in sum.iter_mut().zip(values) {
                                    *acc += v * weight;
                                }
                            }
                        }
                        if base {
                            a[x] = color(sum[0]);
                        }
                        if rough || metal {
                            m[x] = rgba(Vec3::new(1., sum[1].x, sum[2].x));
                        }
                        if emit {
                            e[x] = color(sum[3]);
                        }
                        if through {
                            t[x] = rgba(Vec3::splat(sum[4].x));
                        }
                        if bump {
                            z[x] = sum[5].x;
                        }
                    }
                    Ok(())
                },
            )?;
        let map = |active: bool, pixels: Vec<[u8; 4]>| -> Result<Option<TextureMap>, GraphError> {
            if !active {
                return Ok(None);
            }
            let texture = Texture::from_rgba8(width, height, pixels.into_flattened())?;
            let mut map = TextureMap::new(texture);
            map.wrap_u = wrap;
            map.wrap_v = wrap;
            Ok(Some(map))
        };
        Ok(TextureSet {
            base_color: map(base, albedo)?,
            metallic_roughness: map(rough || metal, metallic_roughness)?,
            emission: map(emit, emission)?,
            transmission: map(through, transmission)?,
            normal: if let Some(b) = self.bump {
                map(true, normals(&heights, options, b))?
            } else {
                None
            },
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scalar_driver_and_dependent_math_are_uniform() {
        let value = super::super::Scalar::seconds();
        let timed = (value * 3.).sin();
        let g = MaterialGraph {
            roughness: Some(Signal::u() * timed),
            ..Default::default()
        };
        let compiled = g.compile().unwrap();
        let shader = compiled.at(Duration::from_secs(1)).unwrap();
        assert_eq!(shader.varying.len(), 2);
        assert_eq!(
            shader.sample_linear(Output::Roughness, Vec2::ONE).unwrap(),
            Vec3::splat(3_f32.sin())
        );
    }
    #[test]
    fn shared_source_has_one_instruction() {
        let noise = Signal::noise([12, 24], 3, 91);
        let g = MaterialGraph {
            base_color: Some(noise.clone()),
            roughness: Some(noise.smoothstep(0.2, 0.7)),
            ..Default::default()
        };
        assert_eq!(g.compile().unwrap().steps.len(), 2);
    }
}

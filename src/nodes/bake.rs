use super::{GraphError, MaterialGraph, Node, Op, Signal};
use crate::texture::{Texture, TextureMap, TextureSet, Wrap};
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use std::{collections::HashMap, sync::Arc};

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

#[derive(Default)]
struct Program<'a> {
    steps: Vec<(&'a Op, [usize; 3])>,
    outputs: [Option<usize>; 6],
}

impl<'a> Program<'a> {
    fn compile(graph: &'a MaterialGraph) -> Result<Self, GraphError> {
        let mut program = Self::default();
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
        self.steps.push((&node.op, args));
        seen.insert(key, i);
        Ok(i)
    }

    fn sample(&self, uv: Vec2, scratch: &mut [Vec3]) -> Result<[Vec3; 6], GraphError> {
        for (index, &(op, args)) in self.steps.iter().enumerate() {
            let v = op.eval(uv, scratch, args);
            if !v.is_finite() {
                return Err(GraphError::NonFinite(index));
            }
            scratch[index] = v;
        }
        Ok(self
            .outputs
            .map(|slot| slot.map_or(Vec3::ONE, |i| scratch[i].clamp(Vec3::ZERO, Vec3::ONE))))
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
    /// Bake one sample per texel with repeating edges.
    pub fn bake(&self, width: u32, height: u32) -> Result<TextureSet, GraphError> {
        self.bake_with(BakeOptions {
            width,
            height,
            ..Default::default()
        })
    }

    pub fn bake_with(&self, options: BakeOptions) -> Result<TextureSet, GraphError> {
        let BakeOptions {
            width,
            height,
            samples_per_axis,
            wrap,
        } = options;
        if !(1..=8192).contains(&width)
            || !(1..=8192).contains(&height)
            || !(1..=4).contains(&samples_per_axis)
        {
            return Err(GraphError::Dimensions);
        }
        if self
            .normal
            .as_ref()
            .is_some_and(|n| !n.strength.is_finite() || n.strength.abs() > 1e12)
        {
            return Err(GraphError::Parameter("invalid bump strength"));
        }
        let program = Program::compile(self)?;
        if program.steps.is_empty() {
            return Ok(TextureSet::default());
        }
        let (w, h) = (width as usize, height as usize);
        let [base, rough, metal, emit, through, bump] = program.outputs.map(|v| v.is_some());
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
                || vec![Vec3::ZERO; program.steps.len()],
                |scratch, (y, (a, m, e, t, z))| -> Result<(), GraphError> {
                    for x in 0..w {
                        let mut sum = [Vec3::ZERO; 6];
                        for j in 0..n {
                            for i in 0..n {
                                let uv =
                                    Vec2::new((x * n + i) as f32 + 0.5, (y * n + j) as f32 + 0.5)
                                        * step;
                                let values = program.sample(uv, scratch)?;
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
            normal: if let Some(b) = &self.normal {
                map(true, normals(&heights, options, b.strength))?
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
    fn shared_source_has_one_instruction() {
        let noise = Signal::noise([12, 24], 3, 91);
        let g = MaterialGraph {
            base_color: Some(noise.clone()),
            roughness: Some(noise.smoothstep(0.2, 0.7)),
            ..Default::default()
        };
        assert_eq!(Program::compile(&g).unwrap().steps.len(), 2);
    }
}

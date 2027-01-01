//! A spatial Brownian bridge between fixed electrodes, with subordinate
//! leaders growing from existing samples. Restrikes reuse the ionized path.

use super::{Random, tubes};
use crate::{
    Instance, Material,
    geometry::{GeometryError, StrandPoint},
};
use glam::{Vec3, vec3};
use std::{f32::consts::TAU, time::Duration};

#[derive(Clone, Copy, Debug)]
pub struct Discharge {
    pub source: Vec3,
    pub sink: Vec3,
    pub radius: f32,
    pub seed: u64,
    /// Fraction of contact separation used for the first midpoint offset.
    pub wander: f32,
    /// Extra displacement at midspan. The contacts remain pinned.
    pub bow: Vec3,
    /// Maximum 64 primary forks. Each can grow two secondary forks.
    pub forks: u8,
    /// Linear RGB radiance of the main channel at peak current.
    pub emission: Vec3,
}

impl Default for Discharge {
    fn default() -> Self {
        Self {
            source: Vec3::Y,
            sink: Vec3::ZERO,
            radius: 0.0025,
            seed: 1,
            wander: 0.128,
            bow: Vec3::ZERO,
            forks: 7,
            emission: vec3(36., 80., 210.),
        }
    }
}

#[derive(Debug, Clone)]
struct Leader {
    path: Vec<Vec3>,
    start: f32,
    end: f32,
}

#[derive(Debug, Clone)]
pub struct ArcChannel {
    spec: Discharge,
    levels: [Vec<Leader>; 3],
}

/// Timings are relative to the onset of a single strike.
#[derive(Clone, Copy, Debug)]
pub struct ArcEnvelope {
    pub leader: Duration,
    /// Zero or one gives a continuous reveal.
    pub steps: u16,
    pub rise: Duration,
    /// E-folding time of the fading return stroke.
    pub decay: Duration,
    pub restrikes: u8,
    pub interval: Duration,
}

impl Default for ArcEnvelope {
    fn default() -> Self {
        Self {
            leader: Duration::from_millis(36),
            steps: 12,
            rise: Duration::from_millis(2),
            decay: Duration::from_millis(38),
            restrikes: 2,
            interval: Duration::from_millis(72),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ArcFlash {
    /// Visible interval along the channel. Animate start from one to zero
    /// for a reverse reveal from the sink toward the source.
    pub start: f32,
    pub reach: f32,
    /// Radiance relative to peak. Zero gives no instances.
    pub intensity: f32,
}

impl ArcFlash {
    pub const PEAK: Self = Self {
        start: 0.,
        reach: 1.,
        intensity: 1.,
    };
}

impl ArcEnvelope {
    pub fn sample(self, elapsed: Duration) -> ArcFlash {
        if elapsed < self.leader {
            let mut reach = elapsed.as_secs_f32() / self.leader.as_secs_f32();
            if self.steps > 1 {
                let n = f32::from(self.steps);
                reach = (reach * n).floor() / n;
            }
            return ArcFlash {
                start: 0.,
                reach,
                intensity: 0.065 * reach,
            };
        }
        let elapsed = elapsed - self.leader;
        let mut intensity: f32 = 0.;
        for i in 0..=self.restrikes {
            let Some(t) = elapsed.checked_sub(self.interval.saturating_mul(u32::from(i))) else {
                break;
            };
            let level = if t < self.rise {
                0.065 + 0.935 * t.as_secs_f32() / self.rise.as_secs_f32()
            } else if t == self.rise {
                1.
            } else if self.decay.is_zero() {
                0.
            } else {
                (-(t - self.rise).as_secs_f32() / self.decay.as_secs_f32()).exp()
            };
            intensity = intensity.max(level * 0.72_f32.powi(i32::from(i)));
        }
        if intensity < 0.001 {
            intensity = 0.;
        }
        ArcFlash {
            intensity,
            ..ArcFlash::PEAK
        }
    }
}

fn bridge(start: Vec3, end: Vec3, wander: f32, segments: usize, random: &mut Random) -> Vec<Vec3> {
    let delta = end - start;
    let axis = delta.normalize();
    let (u, v) = axis.any_orthonormal_pair();
    let mut path = vec![start; segments + 1];
    path[segments] = end;
    let mut stride = segments;
    let mut spread = wander * delta.length();
    while stride > 1 {
        let half = stride / 2;
        for i in (half..segments).step_by(stride) {
            let (s, c) = (TAU * random.unit()).sin_cos();
            let radius = spread * random.range(0.34, 1.08);
            path[i] = path[i - half].lerp(path[i + half], 0.5) + (u * c + v * s) * radius;
        }
        stride = half;
        spread *= 0.58;
    }
    path
}

fn fork(
    parent: &Leader,
    fraction: f32,
    length: f32,
    segments: usize,
    random: &mut Random,
) -> Leader {
    let n = parent.path.len() - 1;
    let j = ((n as f32 * fraction).round() as usize).clamp(1, n - 1);
    let start = parent.start + (parent.end - parent.start) * (j as f32 / n as f32);
    let axis = (parent.path[n] - parent.path[0]).normalize();
    let (u, v) = axis.any_orthonormal_pair();
    let (s, c) = (TAU * random.unit()).sin_cos();
    let dir = (u * c + v * s + axis * random.range(0.24, 1.45)).normalize();
    let origin = parent.path[j];
    let end = (start + (parent.end - parent.start) * random.range(0.16, 0.48)).min(1.);
    Leader {
        path: bridge(origin, origin + dir * length, 0.17, segments, random),
        start,
        end,
    }
}

impl Discharge {
    /// Generate a stable main channel and its attached forks. Animation
    /// changes only the reveal and current, leaving every endpoint fixed.
    pub fn build(self) -> Result<ArcChannel, GeometryError> {
        let length = self.source.distance(self.sink);
        if !length.is_normal()
            || !self.radius.is_finite()
            || self.radius <= 0.
            || !(0.0..=1.).contains(&self.wander)
            || !self.bow.is_finite()
            || !self.emission.is_finite()
            || self.emission.min_element() < 0.
            || self.forks > 64
        {
            return Err(GeometryError::Invalid(
                "invalid discharge dimensions or emission",
            ));
        }
        let mut random = Random(self.seed);
        let mut path = bridge(self.source, self.sink, self.wander, 128, &mut random);
        for (i, p) in path.iter_mut().enumerate().skip(1).take(127) {
            let t = i as f32 / 128.;
            *p += self.bow * (4. * t * (1. - t));
        }
        let trunk = Leader {
            path,
            start: 0.,
            end: 1.,
        };
        let mut primary = Vec::new();
        let mut secondary = Vec::new();
        for i in 0..self.forks {
            let fraction = 0.06 + 0.82 * (f32::from(i) + random.unit()) / f32::from(self.forks);
            let span = length * random.range(0.09, 0.33) * (1. - 0.45 * fraction);
            let path = fork(&trunk, fraction, span, 32, &mut random);
            for j in 0..2 {
                let t = random.range(0.25, 0.44) + 0.27 * j as f32;
                let sub = span * random.range(0.14, 0.5);
                secondary.push(fork(&path, t, sub, 16, &mut random));
            }
            primary.push(path);
        }
        let levels = [vec![trunk], primary, secondary];
        if levels.iter().flatten().any(|leader| {
            leader
                .path
                .windows(2)
                .any(|p| !p[0].distance(p[1]).is_normal())
        }) {
            return Err(GeometryError::Invalid(
                "discharge geometry exceeds coordinate precision",
            ));
        }
        Ok(ArcChannel { spec: self, levels })
    }
}

impl ArcChannel {
    /// Main channel vertices, including source and sink.
    pub fn channel(&self) -> &[Vec3] {
        &self.levels[0][0].path
    }

    /// Access all fork paths for emitter placement or custom rendering.
    pub fn forks(&self) -> impl Iterator<Item = &[Vec3]> {
        self.levels[1..].iter().flatten().map(|l| l.path.as_slice())
    }

    /// Sampled points at equal arc-length intervals, each assigned an
    /// equal fraction of the total power. Useful for secondary lights.
    pub fn light_samples(&self, count: u16) -> impl Iterator<Item = (Vec3, f32)> + '_ {
        let path = self.channel();
        let total: f32 = path.windows(2).map(|w| w[0].distance(w[1])).sum();
        let mut start = 0.;
        let mut i = 0;
        (0..count).map(move |k| {
            let weight = 1. / f32::from(count);
            let distance = total * (f32::from(k) + 0.5) * weight;
            while i < path.len() - 2 && start + path[i].distance(path[i + 1]) < distance {
                start += path[i].distance(path[i + 1]);
                i += 1;
            }
            let t = ((distance - start) / path[i].distance(path[i + 1])).clamp(0., 1.);
            (path[i].lerp(path[i + 1], t), weight)
        })
    }

    /// At most three draw calls, with narrow and progressively dimmer
    /// daughter channels. Set bloom in the linear post pass for a halo.
    pub fn instances(&self, flash: ArcFlash) -> Result<Vec<Instance>, GeometryError> {
        if !(0.0..=1.).contains(&flash.start)
            || !(flash.start..=1.).contains(&flash.reach)
            || !(0.0..=1.).contains(&flash.intensity)
        {
            return Err(GeometryError::Invalid(
                "invalid discharge reveal or brightness",
            ));
        }
        let mut instances = Vec::new();
        if flash.intensity == 0. || flash.start == flash.reach {
            return Ok(instances);
        }
        for (level, leaders) in self.levels.iter().enumerate() {
            let radius = self.spec.radius * [1., 0.52, 0.26][level];
            let paths: Vec<_> = leaders
                .iter()
                .filter_map(|leader| leader.clip(flash, radius, level != 0))
                .collect();
            if paths.is_empty() {
                continue;
            }
            let material = Material {
                albedo: Vec3::ZERO,
                base_ior: 1.,
                emission: self.spec.emission * (flash.intensity * [1., 0.33, 0.105][level]),
                ..Default::default()
            };
            instances.push(Instance::new(tubes(&paths, 5, 1)?, material));
        }
        Ok(instances)
    }
}

impl Leader {
    fn clip(&self, flash: ArcFlash, radius: f32, taper: bool) -> Option<Vec<StrandPoint>> {
        let n = (self.path.len() - 1) as f32;
        let map = |x: f32| n * ((x - self.start) / (self.end - self.start)).clamp(0., 1.);
        let (lo, hi) = (map(flash.start), map(flash.reach));
        if hi <= lo {
            return None;
        }
        let mut points = Vec::new();
        let sample = |t: f32| {
            let i = (t.floor() as usize).min(self.path.len() - 2);
            let position = self.path[i].lerp(self.path[i + 1], t - i as f32);
            let radius = if taper {
                radius * (1. - 0.86 * t / n)
            } else {
                radius
            };
            StrandPoint { position, radius }
        };
        points.push(sample(lo));
        for i in (lo.floor() as usize + 1)..(hi.ceil() as usize) {
            points.push(sample(i as f32));
        }
        points.push(sample(hi));
        points.dedup_by(|a, b| a.position == b.position);
        (points.len() >= 2).then_some(points)
    }
}

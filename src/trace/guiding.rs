//! Path guiding for diffuse transport. Indexed training paths use a
//! separate seed. The distribution stays frozen for the final image.
use super::{PreparedScene, Ray, Sample, dispersion::Band, emitters::luminance};
use crate::{Camera, Material, Projection};
use glam::{IVec3, Vec2, Vec3};
use rayon::prelude::*;
use std::{collections::HashMap, f32::consts::PI};

#[cfg(feature = "gpu")]
mod packed;

const SIDE: usize = 16;
const BINS: usize = SIDE * SIDE;
const MAX_CELLS: usize = 8192;
const CHUNK: u32 = 128;

/// Options for [PreparedScene::with_guiding]. The guide changes where
/// rays are sent. It never supplies cached colors to the image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guiding {
    /// Additional training paths across the whole view. Zero disables.
    pub paths: u32,
    /// Spatial cell width in scene units. Zero estimates the width
    /// from the camera framing and training budget.
    pub cell_size: f32,
    /// Maximum probability of sampling from the guide. Capped at 0.95
    /// to preserve support for unobserved paths. Zero disables.
    pub strength: f32,
}

impl Default for Guiding {
    fn default() -> Self {
        Self {
            paths: 65_536,
            cell_size: 0.0,
            strength: 0.7,
        }
    }
}

impl PreparedScene<'_> {
    /// Train on a reference view for reuse across progressive renders
    /// or nearby camera poses. A new call replaces any existing guide.
    /// Invalid options, invalid cameras and zero bounces disable guiding.
    #[must_use]
    pub fn with_guiding(mut self, camera: &Camera, aspect: f32, options: Guiding) -> Self {
        self.guide = None;
        self.guide = Guide::train(&self, camera, aspect, options).map(Box::new);
        self
    }

    /// Number of populated spatial and normal cells in the frozen guide.
    pub fn guiding_cells(&self) -> usize {
        self.guide.as_ref().map_or(0, |g| g.cells.len())
    }
}

pub(super) fn eligible(m: &Material) -> bool {
    m.transmission == 0.0
        && m.metallic < 0.5
        && m.albedo.max_element() > 0.0
        && !(m.subsurface > 0.0 && m.scattering > 0.0)
}

// Equal solid-angle bins. Measure the projection onto one tangent and
// the angle around it. This puts the poles at the horizon and keeps
// the bins near the normal well shaped.
#[derive(Clone, Copy)]
struct Hemisphere {
    x: Vec3,
    y: Vec3,
    n: Vec3,
}

impl Hemisphere {
    fn new(n: Vec3) -> Self {
        let (x, y) = n.any_orthonormal_pair();
        Self { x, y, n }
    }

    fn bin(self, dir: Vec3) -> usize {
        let x = 0.5 * (dir.dot(self.x) + 1.0);
        let y = dir.dot(self.y).atan2(dir.dot(self.n)) / PI + 0.5;
        let quantize = |u: f32| ((u * SIDE as f32) as usize).min(SIDE - 1);
        quantize(x) + SIDE * quantize(y)
    }

    fn direction(self, bin: usize, jitter: Vec2) -> Vec3 {
        let uv = (Vec2::new((bin % SIDE) as f32, (bin / SIDE) as f32) + jitter) / SIDE as f32;
        let x = 2.0 * uv.x - 1.0;
        let (s, c) = (PI * (uv.y - 0.5)).sin_cos();
        self.x * x + (self.y * s + self.n * c) * (1.0 - x * x).max(0.0).sqrt()
    }
}

// Distinguish opposite sides of thin walls in the same spatial cell.
#[derive(Hash, PartialEq, Eq, Clone, Copy)]
struct Key(IVec3, u8);

impl Key {
    fn new(position: Vec3, normal: Vec3, width: f32) -> Self {
        let axis = normal.abs().max_position();
        let side = (axis as u8) * 2 + u8::from(normal[axis] < 0.0);
        Self((position / width).round().as_ivec3(), side)
    }
}

pub(super) struct Observation {
    position: Vec3,
    normal: Vec3,
    bin: usize,
    prefix: Vec3,
}

impl Observation {
    pub fn new(position: Vec3, normal: Vec3, direction: Vec3, prefix: Vec3) -> Self {
        Self {
            position,
            normal,
            bin: Hemisphere::new(normal).bin(direction),
            prefix,
        }
    }
}

struct Histogram {
    bins: [f64; BINS],
    count: usize,
}

struct Cell {
    cdf: [f32; BINS],
    strength: f32,
}

impl Histogram {
    fn freeze(mut self, strength: f32) -> Option<Cell> {
        if self.count < 8 {
            return None;
        }
        let mut total = 0.0;
        for bin in &mut self.bins {
            total += *bin;
            *bin = total;
        }
        Some(Cell {
            cdf: self.bins.map(|v| (v / total) as f32),
            strength: strength * (self.count as f32 / 32.0).min(1.0),
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Proposal<'a> {
    hemisphere: Hemisphere,
    cdf: &'a [f32; BINS],
    pub strength: f32,
}

impl Proposal<'_> {
    pub fn direction(self, choice: f32, jitter: Vec2) -> Vec3 {
        let bin = self.cdf.partition_point(|&x| x <= choice);
        self.hemisphere.direction(bin, jitter)
    }

    pub fn mixture_pdf(self, dir: Vec3, bsdf_pdf: f32) -> f32 {
        let bin = self.hemisphere.bin(dir);
        let prev = if bin == 0 { 0.0 } else { self.cdf[bin - 1] };
        let guide_pdf = (self.cdf[bin] - prev) * (BINS as f32 / (2.0 * PI));
        (1.0 - self.strength) * bsdf_pdf + self.strength * guide_pdf
    }
}

pub(super) struct Guide {
    width: f32,
    cells: HashMap<Key, Cell>,
}

impl Guide {
    pub fn proposal(&self, position: Vec3, normal: Vec3) -> Option<Proposal<'_>> {
        let cell = self.cells.get(&Key::new(position, normal, self.width))?;
        Some(Proposal {
            hemisphere: Hemisphere::new(normal),
            cdf: &cell.cdf,
            strength: cell.strength,
        })
    }

    fn train(
        scene: &PreparedScene<'_>,
        camera: &Camera,
        aspect: f32,
        options: Guiding,
    ) -> Option<Self> {
        if scene.settings.bounces == 0
            || options.paths == 0
            || !camera.is_valid()
            || !aspect.is_finite()
            || aspect <= 0.0
            || options.strength <= 0.0
            || !options.strength.is_finite()
        {
            return None;
        }
        let width = if options.cell_size == 0.0 {
            let height = match camera.projection {
                Projection::Orthographic { height } => height,
                Projection::Perspective { fov_y } => {
                    2.0 * camera.eye.distance(camera.target) * (0.5 * fov_y).tan()
                }
            };
            height
                / (options.paths as f32 / (1024.0 * aspect))
                    .sqrt()
                    .clamp(1.0, 16.0)
        } else {
            options.cell_size
        };
        if !width.is_finite() || width <= 0.0 {
            return None;
        }
        let rays = camera.rays(aspect);
        let forward = camera.forward();
        let trace = |chunk: u32| {
            let mut records = Vec::new();
            let mut deposits = Vec::new();
            let start = chunk * CHUNK;
            for i in start..start.saturating_add(CHUNK).min(options.paths) {
                let sample = Sample::new(
                    (i / 1024) as usize,
                    scene.settings.seed ^ 0xf837_ba25,
                    i % 1024,
                );
                let ndc = sample.pair(0) * 2.0 - Vec2::ONE;
                let (o, d) = rays.pupil(ndc, sample.disk(2));
                let ray = Ray::new(o, d);
                let axial = d.dot(forward);
                let first =
                    scene
                        .bvh
                        .intersect(&ray, camera.near / axial, camera.far / axial, false);
                let (next, coverage) =
                    scene
                        .bvh
                        .primary(scene.scene, &ray, first, camera.far / axial, sample);
                let mut band = Band::new(i as usize % 3);
                let segment = super::CameraSegment {
                    ray,
                    next,
                    flight: None,
                    near: camera.near / axial,
                    far: camera.far / axial,
                };
                let total = scene.trace_band(segment, sample, &mut band, Some(&mut records), None);
                for record in records.drain(..) {
                    // The contribution after this bounce already contains
                    // BRDF, cosine, reciprocal proposal, MIS and roulette.
                    let energy =
                        luminance((total - record.prefix).max(Vec3::ZERO)) * f64::from(coverage);
                    if energy.is_finite() && energy > 0.0 {
                        let key = Key::new(record.position, record.normal, width);
                        deposits.push((key, record.bin, energy));
                    }
                }
            }
            deposits
        };
        // Bounded batches, indexed parallel collection and ordered merging
        // make floating-point sums independent of the worker schedule.
        let mut histograms = HashMap::new();
        let chunks = options.paths.div_ceil(CHUNK);
        for start in (0..chunks).step_by(128) {
            let batch: Vec<_> = (start..(start + 128).min(chunks))
                .into_par_iter()
                .map(trace)
                .collect();
            for (key, bin, energy) in batch.into_iter().flatten() {
                if histograms.len() >= MAX_CELLS && !histograms.contains_key(&key) {
                    continue;
                }
                let histogram = histograms.entry(key).or_insert_with(|| {
                    Box::new(Histogram {
                        bins: [0.0; BINS],
                        count: 0,
                    })
                });
                histogram.bins[bin] += energy;
                histogram.count += 1;
            }
        }
        let cells: HashMap<_, _> = histograms
            .into_iter()
            .filter_map(|(key, h)| h.freeze(options.strength.min(0.95)).map(|cell| (key, cell)))
            .collect();
        (!cells.is_empty()).then_some(Self { width, cells })
    }
}

#[cfg(test)]
mod tests;

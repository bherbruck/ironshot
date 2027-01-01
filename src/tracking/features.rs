use super::{
    FeatureTrack, PlanarTracker, Quad, ReconstructionError, Reconstructor, Track, TrackingError,
    fit,
};
use crate::Frame;
use glam::{Vec2, Vec3, vec2, vec3};

pub(super) const R: usize = 5;
pub(super) const SIZE: usize = (2 * R + 1) * (2 * R + 1);
type Patch = [f32; SIZE];

pub(super) struct Gray {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<f32>,
}

pub(super) struct Feature {
    pub center: Vec2,
    pub descriptor: Patch,
}

fn normalize(mut patch: Patch) -> Option<Patch> {
    let mean = patch.iter().sum::<f32>() / SIZE as f32;
    let mut energy = 0.;
    for k in &mut patch {
        *k -= mean;
        energy += *k * *k;
    }
    // Flat areas have no meaningful normalized descriptor.
    if energy < 4. * SIZE as f32 {
        return None;
    }
    let scale = energy.sqrt().recip();
    for k in &mut patch {
        *k *= scale;
    }
    Some(patch)
}

fn correlation(a: &Patch, b: &Patch) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

impl Gray {
    pub fn new(frame: &Frame) -> Self {
        let pixels = frame
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32)
                    * (p[3] as f32 / 255.)
            })
            .collect();
        Self {
            width: frame.width,
            height: frame.height,
            pixels,
        }
    }

    fn sample(&self, p: Vec2) -> Option<f32> {
        let p = p - Vec2::splat(0.5);
        if p.min_element() < 0. || p.x >= (self.width - 1) as f32 || p.y >= (self.height - 1) as f32
        {
            return None;
        }
        let i = p.y as usize * self.width + p.x as usize;
        let f = p.fract();
        let row = |i: usize| self.pixels[i] * (1. - f.x) + self.pixels[i + 1] * f.x;
        Some(row(i) * (1. - f.y) + row(i + self.width) * f.y)
    }

    pub fn corners(&self, quad: Quad, limit: usize) -> Vec<Feature> {
        let w = self.width;
        let h = self.height;
        if w <= 2 * R || h <= 2 * R {
            return Vec::new();
        }
        let edges = std::array::from_fn::<_, 4, _>(|i| {
            let a = quad[i];
            let d = quad[(i + 1) % 4] - a;
            let n = d.perp().normalize_or_zero() * d.perp_dot(quad[(i + 2) % 4] - a).signum();
            (a, n)
        });
        let lo = quad.into_iter().reduce(Vec2::min).unwrap().max(Vec2::ZERO);
        let hi = quad
            .into_iter()
            .reduce(Vec2::max)
            .unwrap()
            .min(vec2(w as f32, h as f32));
        if (hi - lo).min_element() <= 0. {
            return Vec::new();
        }
        let area = (hi - lo).element_product();
        let cell = ((area / (limit as f32 * 4.)).sqrt() as usize).max(6);
        let x0 = lo.x as usize;
        let y0 = lo.y as usize;
        let x1 = hi.x.ceil() as usize;
        let y1 = hi.y.ceil() as usize;
        let cols = (x1 - x0).div_ceil(cell);
        let mut best = vec![(0., 0, 0); cols * (y1 - y0).div_ceil(cell)];
        // Sliding 5x5 structure tensor. Keep the strongest Shi-Tomasi
        // corner per tile to bound descriptor matching on busy footage.
        let mut sums = vec![Vec3::ZERO; w];
        let mut ring = vec![Vec3::ZERO; w * 5];
        for y in y0.max(1)..y1.min(h - 1) {
            let mut row = Vec3::ZERO;
            for x in x0.max(1)..x1.min(w - 1) {
                let i = y * w + x;
                let dx = self.pixels[i + 1] - self.pixels[i - 1];
                let dy = self.pixels[i + w] - self.pixels[i - w];
                let g = vec3(dx * dx, dx * dy, dy * dy);
                let old = &mut ring[y % 5 * w + x];
                sums[x] += g - *old;
                *old = g;
                row += sums[x];
                if x >= 6 {
                    row -= sums[x - 5];
                }
                if x < x0 + R + 2 || y < y0 + R + 2 || x - 2 + R >= x1 || y - 2 + R >= y1 {
                    continue;
                }
                let px = x - 2;
                let py = y - 2;
                let slot = &mut best[(py - y0) / cell * cols + (px - x0) / cell];
                let score =
                    (row.x + row.z - ((row.x - row.z).powi(2) + 4. * row.y * row.y).sqrt()) * 0.5;
                if score <= slot.0 || score < 80. {
                    continue;
                }
                let p = vec2(px as f32 + 0.5, py as f32 + 0.5);
                if edges.iter().all(|(a, n)| (p - *a).dot(*n) >= R as f32) {
                    *slot = (score, px, py);
                }
            }
        }
        best.retain(|(score, _, _)| *score > 0.);
        best.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let mut features = Vec::new();
        for (_, x, y) in best {
            let center = vec2(x as f32 + 0.5, y as f32 + 0.5);
            if features
                .iter()
                .any(|f: &Feature| f.center.distance_squared(center) < 25.)
            {
                continue;
            }
            let patch = std::array::from_fn(|i| {
                let side = 2 * R + 1;
                self.pixels[(y - R + i / side) * w + x - R + i % side]
            });
            if let Some(descriptor) = normalize(patch) {
                features.push(Feature { center, descriptor });
                if features.len() == limit {
                    break;
                }
            }
        }
        features
    }

    // Reproject the entire reference patch, then fit its residual translation
    // by a quadratic peak in zero-mean normalized cross-correlation.
    fn refine(&self, f: &Feature, track: &Track) -> Option<(Vec2, Vec2)> {
        let center = track.motion.map(f.center)?;
        let mut points = [Vec2::ZERO; SIZE];
        for (i, p) in points.iter_mut().enumerate() {
            let side = 2 * R + 1;
            let offset = vec2((i % side) as f32, (i / side) as f32) - Vec2::splat(R as f32);
            *p = track.motion.map(f.center + offset)?;
        }
        let score = |delta: Vec2| -> Option<f32> {
            let mut patch = [0.; SIZE];
            for (value, p) in patch.iter_mut().zip(&points) {
                *value = self.sample(*p + delta)?;
            }
            Some(correlation(&f.descriptor, &normalize(patch)?))
        };
        let mut delta = Vec2::ZERO;
        for radius in [1., 1., 0.5] {
            let zero = score(delta)?;
            let offset = |axis: Vec2| -> Option<f32> {
                let l = score(delta - radius * axis)?;
                let r = score(delta + radius * axis)?;
                let curvature = 2. * zero - l - r;
                Some(if curvature > 1e-5 {
                    (0.5 * (r - l) / curvature).clamp(-1., 1.)
                } else if r > l {
                    1.
                } else {
                    -1.
                })
            };
            let step = vec2(offset(Vec2::X)?, offset(Vec2::Y)?);
            delta += radius * step;
        }
        (score(delta)? > 0.8).then_some((f.center, center + delta))
    }
}

pub(super) fn estimate(
    settings: PlanarTracker,
    a: &Frame,
    b: &Frame,
    quad: Quad,
) -> Result<Track, TrackingError> {
    let features = Gray::new(a).corners(quad, settings.max_features);
    if features.len() < settings.min_inliers {
        return Err(TrackingError::Lost);
    }
    let gray = Gray::new(b);
    let size = vec2(b.width as f32, b.height as f32);
    let bounds = [Vec2::ZERO, vec2(size.x, 0.), size, vec2(0., size.y)];
    // On a busy plate a small tracked object may have no corners among
    // the strongest global responses. Try its neighborhood first, falling
    // back to the entire frame after large displacements.
    let lo = quad.into_iter().reduce(Vec2::min).unwrap();
    let hi = quad.into_iter().reduce(Vec2::max).unwrap();
    let pad = ((hi - lo) * 0.5).max(Vec2::splat(32.));
    let lo = (lo - pad).max(Vec2::ZERO);
    let hi = (hi + pad).min(size);
    if (hi - lo).min_element() > 0. && (hi - lo).element_product() < size.element_product() * 0.6 {
        let local = [lo, vec2(hi.x, lo.y), hi, vec2(lo.x, hi.y)];
        if let Ok(track) = search(settings, &features, &gray, quad, local) {
            return Ok(track);
        }
    }
    search(settings, &features, &gray, quad, bounds)
}

pub(super) fn mutual_matches(features: &[Feature], target: &[Feature]) -> Vec<(usize, usize)> {
    let mut reverse = vec![(0., usize::MAX); target.len()];
    let mut candidates = Vec::new();
    for (i, f) in features.iter().enumerate() {
        let mut winner = (0., usize::MAX);
        let mut second = 0.;
        for (j, g) in target.iter().enumerate() {
            let score = correlation(&f.descriptor, &g.descriptor);
            if score > reverse[j].0 {
                reverse[j] = (score, i);
            }
            if score > winner.0 {
                second = winner.0;
                winner = (score, j);
            } else if score > second {
                second = score;
            }
        }
        // Squared descriptor distance is proportional to 1 - correlation.
        if winner.0 > 0.65 && 1. - winner.0.min(1.) < 0.8 * (1. - second) {
            candidates.push((i, winner.1));
        }
    }
    candidates.retain(|&(i, j)| reverse[j].1 == i);
    candidates
}

impl Reconstructor {
    /// Match distinctive corner patches on consecutive decoded frames. All
    /// plates must match the lens resolution. A feature budget of 256 to 512
    /// per frame is a good starting point. Use 10..=1024.
    ///
    /// A missed match starts a fresh track. Supply external [FeatureTrack]s
    /// instead for large rotations, changes in scale or long occlusions.
    pub fn detect(
        self,
        frames: &[Frame],
        limit: usize,
    ) -> Result<Vec<FeatureTrack>, ReconstructionError> {
        let mut detector = FeatureDetector::new(self.size, limit)?;
        for frame in frames {
            detector.push(frame)?;
        }
        detector.finish()
    }
}

/// Incremental version of [Reconstructor::detect]. Feed a reusable [Frame]
/// one image at a time. Only the last set of descriptors and the tracked
/// coordinates are retained between calls.
pub struct FeatureDetector {
    size: [u32; 2],
    limit: usize,
    count: usize,
    previous: Vec<Feature>,
    ids: Vec<Option<usize>>,
    tracks: Vec<FeatureTrack>,
}

impl FeatureDetector {
    /// Start a sequence at a fixed image size, with 10..=1024 corners per view.
    pub fn new(size: [u32; 2], limit: usize) -> Result<Self, ReconstructionError> {
        if !(10..=1024).contains(&limit) || size.contains(&0) {
            return Err(ReconstructionError::Input);
        }
        Ok(Self {
            size,
            limit,
            count: 0,
            previous: Vec::new(),
            ids: Vec::new(),
            tracks: Vec::new(),
        })
    }

    /// Match a decoded image to its predecessor. Maximum 96 views.
    pub fn push(&mut self, frame: &Frame) -> Result<(), ReconstructionError> {
        if self.count >= 96 || [frame.width(), frame.height()] != self.size {
            return Err(ReconstructionError::Input);
        }
        let [w, h] = self.size.map(|n| n as f32);
        let bounds = [Vec2::ZERO, vec2(w, 0.), vec2(w, h), vec2(0., h)];
        let target = Gray::new(frame).corners(bounds, self.limit);
        let mut next = vec![None; target.len()];
        for (a, b) in mutual_matches(&self.previous, &target) {
            let id = self.ids[a].unwrap_or_else(|| {
                let mut pixels = vec![None; self.count];
                pixels[self.count - 1] = Some(self.previous[a].center);
                self.tracks.push(FeatureTrack {
                    pixels,
                    anchor: None,
                });
                self.tracks.len() - 1
            });
            self.tracks[id].pixels.push(Some(target[b].center));
            next[b] = Some(id);
        }
        self.previous = target;
        self.ids = next;
        self.count += 1;
        Ok(())
    }

    /// Emit tracks observed in at least two frames, padding missing views with None.
    pub fn finish(mut self) -> Result<Vec<FeatureTrack>, ReconstructionError> {
        if self.count < 2 {
            return Err(ReconstructionError::Input);
        }
        for track in &mut self.tracks {
            track.pixels.resize(self.count, None);
        }
        Ok(self.tracks)
    }
}

fn search(
    settings: PlanarTracker,
    features: &[Feature],
    gray: &Gray,
    quad: Quad,
    bounds: Quad,
) -> Result<Track, TrackingError> {
    let target = gray.corners(bounds, settings.max_features * 2);
    let pairs: Vec<_> = mutual_matches(features, &target)
        .into_iter()
        .map(|(i, j)| (features[i].center, target[j].center))
        .collect();
    let coarse = PlanarTracker {
        tolerance: settings.tolerance.max(2.5),
        ..settings
    };
    let mut track = fit::consensus(coarse, &pairs)?;
    track.motion.map_quad(quad)?;
    for _ in 0..2 {
        let pairs: Vec<_> = features
            .iter()
            .filter_map(|f| gray.refine(f, &track))
            .collect();
        track = fit::consensus(settings, &pairs)?;
    }
    Ok(track)
}

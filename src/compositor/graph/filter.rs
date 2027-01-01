//! Filters operate directly on scalar coverages or premultiplied RGBA.
use super::CompositeError;
use glam::{Affine2, DVec4, Vec2, Vec3, Vec4, vec2};
use rayon::prelude::*;
use std::{
    collections::VecDeque,
    ops::{Add, Mul, Sub},
};

pub(super) trait Pixel:
    Send + Sync + Copy + Default + Add<Output = Self> + Mul<f32, Output = Self>
{
    type Wide: Copy
        + Default
        + Add<Output = Self::Wide>
        + Sub<Output = Self::Wide>
        + Mul<f64, Output = Self::Wide>;
    fn wide(self) -> Self::Wide;
    fn narrow(x: Self::Wide) -> Self;
}

impl Pixel for f32 {
    type Wide = f64;
    fn wide(self) -> f64 {
        self.into()
    }
    fn narrow(x: f64) -> Self {
        x as f32
    }
}
impl Pixel for Vec4 {
    type Wide = DVec4;
    fn wide(self) -> DVec4 {
        self.as_dvec4()
    }
    fn narrow(x: DVec4) -> Self {
        x.as_vec4()
    }
}

// Outside the canvas is transparent black, including a fractional sample
// straddling an edge. Integer coordinates here refer to texel centers.
fn bilinear<T: Pixel>(src: &[T], w: usize, h: usize, p: Vec2) -> T {
    if p.x <= -1. || p.y <= -1. || p.x >= w as f32 || p.y >= h as f32 {
        return T::default();
    }
    let [x, y] = p.floor().as_ivec2().to_array();
    let at = |x: i32, y: i32| {
        if (x as usize) < w && (y as usize) < h {
            src[y as usize * w + x as usize]
        } else {
            T::default()
        }
    };
    let f = p - p.floor();
    let row = |j| at(x, j) * (1. - f.x) + at(x + 1, j) * f.x;
    row(y) * (1. - f.y) + row(y + 1) * f.y
}

pub(super) fn transform<T: Pixel>(
    src: &[T],
    w: usize,
    h: usize,
    pose: Affine2,
) -> Result<Vec<T>, CompositeError> {
    if !pose.is_finite() {
        return Err(CompositeError::Invalid("transform"));
    }
    if pose.matrix2.determinant() == 0. {
        return Ok(vec![T::default(); src.len()]);
    }
    let inverse = pose.inverse();
    if !inverse.is_finite() {
        return Err(CompositeError::Invalid("inverse transform"));
    }
    Ok((0..src.len())
        .into_par_iter()
        .map(|i| {
            let center = vec2((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            bilinear(
                src,
                w,
                h,
                inverse.transform_point2(center) - Vec2::splat(0.5),
            )
        })
        .collect())
}

pub(super) fn motion(src: &[Vec4], w: usize, h: usize, offset: Vec2, samples: u16) -> Vec<Vec4> {
    let weight = 1. / f32::from(samples);
    let taps: Vec<_> = (0..samples)
        .map(|n| offset * ((f32::from(n) + 0.5) * weight - 0.5))
        .collect();
    (0..src.len())
        .into_par_iter()
        .map(|i| {
            let p = vec2((i % w) as f32, (i / w) as f32);
            taps.iter()
                .map(|d| bilinear(src, w, h, p + *d) * weight)
                .sum()
        })
        .collect()
}

fn transpose<T: Pixel>(input: &[T], out: &mut [T], w: usize, h: usize) {
    out.par_chunks_mut(h).enumerate().for_each(|(x, column)| {
        for (y, p) in column.iter_mut().enumerate() {
            *p = input[y * w + x];
        }
    });
}

fn exact<T: Pixel>(src: &[T], dst: &mut [T], weights: &[f32]) {
    for (i, p) in dst.iter_mut().enumerate() {
        let mut sum = src[i] * weights[0];
        for (j, &weight) in weights.iter().enumerate().skip(1) {
            let left = i.saturating_sub(j);
            let right = (i + j).min(src.len() - 1);
            sum = sum + src[left] * weight + src[right] * weight;
        }
        *p = sum;
    }
}

fn box_filter<T: Pixel>(src: &[T], dst: &mut [T], radius: usize) {
    let last = src.len() - 1;
    let weight = 1. / (2 * radius + 1) as f64;
    let mut sum = src[0].wide() * (radius + 1) as f64;
    for j in 1..=radius {
        sum = sum + src[j.min(last)].wide();
    }
    for (i, p) in dst.iter_mut().enumerate() {
        *p = T::narrow(sum * weight);
        sum = (sum - src[i.saturating_sub(radius)].wide()) + src[(i + radius + 1).min(last)].wide();
    }
}

/// Small radii use sampled Gaussian weights. Above six pixels, three
/// running-sum boxes with matching total variance bound work per pixel.
/// Edges repeat their last pixel to keep a constant image constant.
pub(super) fn blur<T: Pixel>(src: &mut [T], width: usize, height: usize, sigma: f32) {
    if sigma <= 0.0001 {
        return;
    }
    let mut scratch = vec![T::default(); src.len()];
    let mut weights = Vec::new();
    let mut radii = [0; 3];
    if sigma <= 6. {
        for x in 0..=(3. * sigma).ceil() as usize {
            weights.push((-0.5 * (x as f32 / sigma).powi(2)).exp());
        }
        let norm = 2. * weights.iter().sum::<f32>() - 1.;
        for x in &mut weights {
            *x /= norm;
        }
    } else {
        let small = (((4. * sigma * sigma + 1.).sqrt().floor() as usize) - 1) / 2;
        let k = small as f32;
        let large = ((sigma * sigma - k * (k + 1.)) * 3. / (2. * k + 2.)).round() as usize;
        radii.fill(small);
        radii[..large.min(3)].fill(small + 1);
    }
    for (w, h) in [(width, height), (height, width)] {
        src.par_chunks_mut(w)
            .zip(scratch.par_chunks_mut(w))
            .for_each(|(a, b)| {
                if !weights.is_empty() {
                    exact(a, b, &weights);
                } else {
                    box_filter(a, b, radii[0]);
                    box_filter(b, a, radii[1]);
                    box_filter(a, b, radii[2]);
                }
            });
        transpose(&scratch, src, w, h);
    }
}

pub(super) fn expand(src: &mut [f32], width: usize, height: usize, radius: i32) {
    if radius == 0 {
        return;
    }
    let r = radius.unsigned_abs() as usize;
    let mut scratch = vec![0.; src.len()];
    for (w, h) in [(width, height), (height, width)] {
        src.par_chunks(w)
            .zip(scratch.par_chunks_mut(w))
            .for_each_init(VecDeque::<usize>::new, |queue, (row, out)| {
                queue.clear();
                let mut next = 0;
                for (i, p) in out.iter_mut().enumerate() {
                    while queue.front().is_some_and(|&j| j + r < i) {
                        queue.pop_front();
                    }
                    while next < row.len() && next <= i + r {
                        while queue.back().is_some_and(|&j| {
                            if radius > 0 {
                                row[j] <= row[next]
                            } else {
                                row[j] >= row[next]
                            }
                        }) {
                            queue.pop_back();
                        }
                        queue.push_back(next);
                        next += 1;
                    }
                    *p = row[queue[0]];
                }
            });
        transpose(&scratch, src, w, h);
    }
}

/// Soft-knee highlight extraction and a tinted two-band halo. Light
/// contributes to both RGB and coverage beyond the original silhouette.
#[derive(Debug, Clone, Copy)]
pub struct Glow {
    pub threshold: f32,
    pub knee: f32,
    /// Standard deviation of the wide band, in pixels.
    pub sigma: f32,
    pub intensity: f32,
    pub tint: Vec3,
}

impl Default for Glow {
    fn default() -> Self {
        Self {
            threshold: 0.8,
            knee: 0.2,
            sigma: 16.,
            intensity: 0.6,
            tint: Vec3::ONE,
        }
    }
}

impl Glow {
    pub(super) fn valid(self) -> bool {
        self.threshold.is_finite()
            && self.threshold >= 0.
            && self.knee.is_finite()
            && self.knee >= 0.
            && (0.0..=512.).contains(&self.sigma)
            && self.intensity.is_finite()
            && self.intensity >= 0.
            && self.tint.is_finite()
            && self.tint.min_element() >= 0.
    }

    pub(super) fn apply(self, src: &mut [Vec4], w: usize, h: usize) {
        if self.intensity == 0. || self.sigma == 0. {
            return;
        }
        let k = self.knee.min(self.threshold);
        let mut halo: Vec<_> = src
            .par_iter()
            .map(|&p| {
                let color = super::color::straight(p).max(Vec3::ZERO);
                let bright = color.max_element();
                if bright <= 0. {
                    return Vec4::ZERO;
                }
                let d = bright - self.threshold;
                let soft = if k > 0. {
                    (d + k).clamp(0., 2. * k).powi(2) / (4. * k)
                } else {
                    0.
                };
                let power = d.max(soft) * p.w;
                (color * self.tint * (power / bright)).extend(power)
            })
            .collect();
        let small = self.sigma * 0.23;
        // Successive variances add. Reuse one halo for both scales.
        for (sigma, amount) in [
            (small, 0.4),
            ((self.sigma * self.sigma - small * small).sqrt(), 0.6),
        ] {
            blur(&mut halo, w, h, sigma);
            src.par_iter_mut().zip(halo.par_iter()).for_each(|(p, &v)| {
                let add = v * (amount * self.intensity);
                let alpha = p.w + (1. - p.w) * add.w.clamp(0., 1.);
                *p = (p.truncate() + add.truncate()).extend(alpha);
            });
        }
    }
}

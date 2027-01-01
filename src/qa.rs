//! Picture measurements shared by the CLI, reference checks and host software.
//! Display-space errors use byte levels. Fully transparent RGB is ignored.
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("picture needs one RGBA8 value per pixel and nonzero dimensions")]
    Invalid,
    #[error("pictures have different dimensions")]
    Size,
    #[error("the selected region is empty")]
    Empty,
}

#[derive(Clone, Copy)]
pub struct Picture<'a> {
    width: usize,
    height: usize,
    pixels: &'a [[u8; 4]],
}
impl<'a> Picture<'a> {
    pub fn new(width: u32, height: u32, rgba: &'a [u8]) -> Result<Self, Error> {
        let (pixels, rest) = rgba.as_chunks::<4>();
        let (width, height) = (width as usize, height as usize);
        if !rest.is_empty() || pixels.is_empty() || width.checked_mul(height) != Some(pixels.len())
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }
    pub fn from_frame(frame: &'a crate::Frame) -> Self {
        Self {
            width: frame.width,
            height: frame.height,
            pixels: frame.rgba().as_chunks::<4>().0,
        }
    }

    /// Measure visible color over black and hash the raw, straight-alpha bytes.
    pub fn measure(self) -> Metrics {
        let mut digest = Sha256::new();
        let mut hist = [0u64; 256];
        let mut bright = 0;
        let mut dark = 0;
        let mut visible = 0;
        let mut sum = 0.;
        let mut bounds = None;
        for (i, p) in self.pixels.iter().enumerate() {
            if p[3] > 0 {
                visible += 1;
                extend(&mut bounds, i % self.width, i / self.width);
                bright += usize::from(p[..3].contains(&255));
                dark += usize::from(p[..3] == [0, 0, 0]);
            }
            let y = luma(p);
            sum += y;
            hist[y.round() as usize] += 1;
        }
        for row in self.pixels.chunks_exact(self.width) {
            digest.update(row.as_flattened());
        }
        let n = self.pixels.len() as f64;
        let percentile = |fraction: f64| {
            let mut count = 0;
            hist.iter()
                .position(|&v| {
                    count += v;
                    count as f64 >= fraction * n
                })
                .unwrap_or(255) as u8
        };
        Metrics {
            width: self.width,
            height: self.height,
            rgba_sha256: format!("{:x}", digest.finalize()),
            alpha_bounds: bounds,
            visible_pixels: visible,
            saturated_pixels: bright,
            black_pixels: dark,
            luma_mean: sum / n,
            luma_percentiles: [percentile(0.05), percentile(0.5), percentile(0.95)],
        }
    }

    /// Compare against a reference. With a threshold, ignore reference pixels
    /// within that many levels of its top-left color in every RGB channel.
    pub fn compare(self, reference: Self, background: Option<u8>) -> Result<Difference, Error> {
        if (self.width, self.height) != (reference.width, reference.height) {
            return Err(Error::Size);
        }
        let corner = reference.pixels[0];
        let (mut n, mut changed, mut peak) = (0usize, 0usize, 0u8);
        let (mut absolute, mut squared, mut alpha) = (0u64, 0u64, 0u64);
        let mut worst = [0, 0];
        let mut similarity = 0.;
        let mut blocks = 0;
        for top in (0..self.height).step_by(8) {
            for left in (0..self.width).step_by(8) {
                let mut moments = [0.; 5];
                let mut samples = 0.;
                for y in top..(top + 8).min(self.height) {
                    for x in left..(left + 8).min(self.width) {
                        let i = y * self.width + x;
                        let (a, b) = (&self.pixels[i], &reference.pixels[i]);
                        if background.is_some_and(|t| (0..3).all(|c| b[c].abs_diff(corner[c]) <= t))
                        {
                            continue;
                        }
                        if n == 0 {
                            worst = [x, y];
                        }
                        n += 1;
                        alpha += a[3].abs_diff(b[3]) as u64;
                        changed += usize::from(a != b && (a[3] != 0 || b[3] != 0));
                        for c in 0..3 {
                            let d = visible(a, c).abs_diff(visible(b, c));
                            absolute += u64::from(d);
                            squared += u64::from(d).pow(2);
                            if d > peak {
                                peak = d;
                                worst = [x, y];
                            }
                        }
                        let (u, v) = (luma(a), luma(b));
                        for (s, d) in moments.iter_mut().zip([u, v, u * u, v * v, u * v]) {
                            *s += d;
                        }
                        samples += 1.;
                    }
                }
                if samples > 0. {
                    let [a, b, aa, bb, ab] = moments.map(|x| x / samples);
                    let (c1, c2) = (2.55_f64.powi(2), 7.65_f64.powi(2));
                    similarity += ((2. * a * b + c1) * (2. * (ab - a * b) + c2))
                        / ((a * a + b * b + c1) * (aa - a * a + bb - b * b + c2));
                    blocks += 1;
                }
            }
        }
        if n == 0 {
            return Err(Error::Empty);
        }
        let channels = 3. * n as f64;
        let rmse = (squared as f64 / channels).sqrt();
        Ok(Difference {
            pixels: n,
            changed_pixels: changed,
            mae: absolute as f64 / channels,
            rmse,
            peak,
            worst,
            alpha_mae: alpha as f64 / n as f64,
            psnr_db: (rmse > 0.).then(|| 20. * (255. / rmse).log10()),
            block_ssim: (similarity / blocks as f64).clamp(-1., 1.),
        })
    }
}
fn visible(p: &[u8; 4], c: usize) -> u8 {
    ((p[c] as u16 * p[3] as u16 + 127) / 255) as u8
}
fn luma(p: &[u8; 4]) -> f64 {
    let y = 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
    (y * p[3] as f64 / 255.).min(255.)
}

#[derive(Debug, Serialize)]
pub struct Metrics {
    pub width: usize,
    pub height: usize,
    pub rgba_sha256: String,
    pub visible_pixels: usize,
    pub saturated_pixels: usize,
    pub black_pixels: usize,
    /// [left, top, right, bottom], upper edges exclusive.
    pub alpha_bounds: Option<[usize; 4]>,
    pub luma_mean: f64,
    pub luma_percentiles: [u8; 3],
}

#[derive(Debug, Serialize)]
pub struct Difference {
    pub pixels: usize,
    pub changed_pixels: usize,
    pub mae: f64,
    pub rmse: f64,
    pub alpha_mae: f64,
    pub peak: u8,
    pub worst: [usize; 2],
    /// None indicates identical visible RGB.
    pub psnr_db: Option<f64>,
    pub block_ssim: f64,
}

fn extend(bounds: &mut Option<[usize; 4]>, x: usize, y: usize) {
    let b = bounds.get_or_insert([x, y, x + 1, y + 1]);
    b[0] = b[0].min(x);
    b[1] = b[1].min(y);
    b[2] = b[2].max(x + 1);
    b[3] = b[3].max(y + 1);
}

#[derive(Default, Debug, Serialize)]
pub struct Part {
    pub visible_pixels: usize,
    pub bounds: Option<[usize; 4]>,
    pub touches_edge: bool,
}

/// Aggregate by the exact integer pick ID. Edge contact is a review hint.
pub fn parts(frame: &crate::Frame) -> BTreeMap<u32, Part> {
    let mut parts = BTreeMap::<u32, Part>::new();
    for (i, &id) in frame.ids().iter().enumerate() {
        if id == 0 {
            continue;
        }
        let (x, y) = (i % frame.width, i / frame.width);
        let p = parts.entry(id).or_default();
        p.visible_pixels += 1;
        extend(&mut p.bounds, x, y);
        p.touches_edge |= x == 0 || y == 0 || x + 1 == frame.width || y + 1 == frame.height;
    }
    parts
}

/// Retains two previous frames plus the first for seam checks.
#[derive(Default)]
pub struct History {
    size: (usize, usize),
    first: Vec<u8>,
    before: Vec<u8>,
    last: Vec<u8>,
}

/// Compare motion against a reference in display-space RGB over black.
/// Stores only the last signed RGB residual and, optionally, the first.
#[derive(Default)]
pub struct TemporalHistory {
    size: (usize, usize),
    last: Vec<[i16; 3]>,
    first: Option<Vec<[i16; 3]>>,
    has_step: bool,
}

impl TemporalHistory {
    /// Enable `looping` to measure the last-to-first transition with [Self::seam].
    pub fn new(looping: bool) -> Self {
        Self {
            first: looping.then(Vec::new),
            ..Self::default()
        }
    }

    /// Mean absolute difference between signed interframe changes, in byte
    /// levels (0 to 510). The first pair establishes the baseline and returns
    /// `None`. A size mismatch leaves the previous pair intact.
    pub fn push(
        &mut self,
        picture: Picture<'_>,
        reference: Picture<'_>,
    ) -> Result<Option<f64>, Error> {
        let size = (picture.width, picture.height);
        if size != (reference.width, reference.height)
            || (!self.last.is_empty() && size != self.size)
        {
            return Err(Error::Size);
        }
        // (A_now - A_prev) - (B_now - B_prev) = (A_now - B_now) - (A_prev - B_prev).
        let residuals = picture.pixels.iter().zip(reference.pixels).map(|(a, b)| {
            std::array::from_fn(|c| i16::from(visible(a, c)) - i16::from(visible(b, c)))
        });
        if self.last.is_empty() {
            self.size = size;
            self.last.extend(residuals);
            if let Some(first) = &mut self.first {
                first.clone_from(&self.last);
            }
            return Ok(None);
        }
        self.has_step = true;
        let mut sum = 0u64;
        for (last, current) in self.last.iter_mut().zip(residuals) {
            sum += residual_distance(*last, current);
            *last = current;
        }
        Ok(Some(sum as f64 / (3. * self.last.len() as f64)))
    }

    /// Temporal MAE for the loop seam, if enabled and at least two pairs were supplied.
    pub fn seam(&self) -> Option<f64> {
        let first = self.first.as_ref()?;
        self.has_step.then(|| {
            let sum: u64 = first
                .iter()
                .zip(&self.last)
                .map(|(&a, &b)| residual_distance(a, b))
                .sum();
            sum as f64 / (3. * first.len() as f64)
        })
    }
}

fn residual_distance(a: [i16; 3], b: [i16; 3]) -> u64 {
    a.into_iter()
        .zip(b)
        .map(|(x, y)| u64::from(x.abs_diff(y)))
        .sum()
}

#[derive(Debug, Default, Serialize)]
pub struct Changes {
    pub luma_step: Option<f64>,
    /// Mean luma overshoot beyond the interval between adjacent frames.
    pub previous_pop: Option<f64>,
    /// Fraction of pixels changing by 10% or more of display range.
    pub rising: Option<f64>,
    pub falling: Option<f64>,
}

fn difference(a: &[u8], b: &[u8]) -> f64 {
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    sum as f64 / a.len() as f64
}

impl History {
    pub fn push(&mut self, picture: Picture<'_>) -> Result<Changes, Error> {
        let size = (picture.width, picture.height);
        let mut result = Changes::default();
        if self.first.is_empty() {
            self.size = size;
        } else if size != self.size {
            return Err(Error::Size);
        }
        let pixels: Vec<_> = picture
            .pixels
            .iter()
            .map(|p| luma(p).round() as u8)
            .collect();
        let n = pixels.len() as f64;
        if self.last.is_empty() {
            self.first.clone_from(&pixels);
        } else {
            result.luma_step = Some(difference(&self.last, &pixels));
            let mut rising = 0usize;
            let mut falling = 0usize;
            for (&l, &r) in self.last.iter().zip(&pixels) {
                rising += usize::from(r.saturating_sub(l) >= 26);
                falling += usize::from(l.saturating_sub(r) >= 26);
            }
            result.rising = Some(rising as f64 / n);
            result.falling = Some(falling as f64 / n);
        }
        if !self.before.is_empty() {
            let mut sum = 0u64;
            for ((&a, &b), &c) in self.before.iter().zip(&self.last).zip(&pixels) {
                sum += b.abs_diff(b.clamp(a.min(c), a.max(c))) as u64;
            }
            result.previous_pop = Some(sum as f64 / n);
        }
        self.before = std::mem::replace(&mut self.last, pixels);
        Ok(result)
    }
    pub fn seam(&self) -> Option<f64> {
        (!self.before.is_empty()).then(|| difference(&self.first, &self.last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_uses_visible_rgb_and_separate_alpha() {
        let a = Picture::new(2, 1, &[255, 255, 0, 0, 30, 40, 50, 255]).unwrap();
        let b = Picture::new(2, 1, &[0, 0, 0, 0, 24, 40, 50, 255]).unwrap();
        let diff = a.compare(b, None).unwrap();
        assert_eq!(diff.changed_pixels, 1);
        assert_eq!(diff.mae, 1.);
        assert_eq!(diff.worst, [1, 0]);
        assert_eq!(a.compare(b, Some(8)).unwrap().mae, 2.);
        assert!(a.compare(a, None).unwrap().psnr_db.is_none());
        assert!((a.compare(a, None).unwrap().block_ssim - 1.).abs() < 1e-10);
        assert_eq!(a.measure().alpha_bounds, Some([1, 0, 2, 1]));
        assert!(matches!(a.compare(b, Some(255)), Err(Error::Empty)));
    }
    #[test]
    fn single_frame_flash_and_seam() {
        let black = Picture::new(1, 1, &[0, 0, 0, 255]).unwrap();
        let white = Picture::new(1, 1, &[255; 4]).unwrap();
        let mut h = History::default();
        assert!(h.push(black).unwrap().luma_step.is_none());
        assert_eq!(h.push(white).unwrap().rising, Some(1.));
        assert_eq!(h.seam(), Some(255.));
        assert_eq!(h.push(black).unwrap().previous_pop, Some(255.));
        assert_eq!(h.seam(), Some(0.));
        assert!(h.push(Picture::new(2, 1, &[0; 8]).unwrap()).is_err());
        assert_eq!(h.seam(), Some(0.));
    }

    #[test]
    fn temporal_errors_keep_sign_and_skip_invalid_pairs() {
        let black = Picture::new(1, 1, &[0, 0, 0, 255]).unwrap();
        let white = Picture::new(1, 1, &[255; 4]).unwrap();
        let wrong_size = Picture::new(2, 1, &[0; 8]).unwrap();
        let mut history = TemporalHistory::new(true);
        assert_eq!(history.push(black, white).unwrap(), None);
        assert_eq!(history.seam(), None);
        assert!(history.push(white, wrong_size).is_err());
        assert!(history.push(wrong_size, wrong_size).is_err());
        assert_eq!(history.push(white, black).unwrap(), Some(510.));
        assert_eq!(history.push(white, black).unwrap(), Some(0.));
        assert_eq!(history.seam(), Some(510.));
        assert_eq!(history.push(white, white).unwrap(), Some(255.));
        assert_eq!(history.seam(), Some(255.));
    }

    #[test]
    fn temporal_errors_composite_each_channel_before_subtraction() {
        let invisible = Picture::new(1, 1, &[255, 128, 32, 0]).unwrap();
        let red = Picture::new(1, 1, &[255, 0, 0, 128]).unwrap();
        let green = Picture::new(1, 1, &[0, 255, 0, 64]).unwrap();
        let black = Picture::new(1, 1, &[0, 0, 0, 255]).unwrap();
        let mut history = TemporalHistory::default();
        assert_eq!(history.push(black, invisible).unwrap(), None);
        assert_eq!(history.push(red, green).unwrap(), Some(64.));
        assert_eq!(history.seam(), None);
    }
}

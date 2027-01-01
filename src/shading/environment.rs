//! Latitude-longitude environment sampling following Bloodshot's +Y-up dome.
//! A texel is a constant source over its spherical patch, including at the poles.

mod area;

pub use area::{AreaLight, AreaShape};
use glam::{DVec3, Vec2, Vec3};
use std::{
    f64::consts::{PI, TAU},
    fmt,
    sync::Arc,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HdriError {
    #[error("expected one RGB value per texel in a nonempty {width}×{height} environment")]
    Dimensions { width: u32, height: u32 },
    #[error("environment texel {0} has negative or non-finite radiance")]
    Texel(usize),
    #[error("environment strength must be nonnegative and must produce finite radiance")]
    Strength,
    #[error("environment rotation must be finite")]
    Rotation,
    #[cfg(feature = "import")]
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[cfg(feature = "import")]
    #[error(transparent)]
    Image(#[from] image::ImageError),
}

/// An immutable, scene-linear HDR panorama. Cloning shares both the image
/// and sampling tables, allowing inexpensive animation of rotation and gain.
#[derive(Clone, PartialEq)]
pub struct Hdri {
    dome: Arc<Dome>,
    rotation: f32,
    strength: f32,
}

impl fmt::Debug for Hdri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hdri")
            .field("dimensions", &self.dimensions())
            .field("rotation", &self.rotation)
            .field("strength", &self.strength)
            .finish_non_exhaustive()
    }
}

#[derive(PartialEq)]
struct Dome {
    width: usize,
    pixels: Vec<Vec3>,
    // Each CDF stores inclusive upper bounds. Keep double precision so a bright
    // sun does not round the rest of the sky out of the distribution.
    rows: Vec<f64>,
    columns: Vec<f64>,
    cos_edges: Vec<f64>,
    mean: Vec3,
    peak: f32,
}

fn luminance(rgb: Vec3) -> f64 {
    rgb.as_dvec3().dot(DVec3::new(0.2126, 0.7152, 0.0722))
}

impl Hdri {
    /// Supply unscaled RGB radiance in row-major order, north at the top.
    /// At zero rotation the center faces +Z and the first quarter faces +X.
    pub fn new(width: u32, height: u32, pixels: Vec<Vec3>) -> Result<Self, HdriError> {
        if width == 0
            || height == 0
            || (width as usize).checked_mul(height as usize) != Some(pixels.len())
        {
            return Err(HdriError::Dimensions { width, height });
        }
        let width = width as usize;
        let height = height as usize;
        let mut columns = Vec::with_capacity(pixels.len());
        let mut rows = Vec::with_capacity(height);
        let cos_edges: Vec<_> = (0..=height)
            .map(|y| (PI * y as f64 / height as f64).cos())
            .collect();
        let mut peak = 0.0f32;
        let mut integral = DVec3::ZERO;
        let mut total = 0.0;
        for (y, row) in pixels.chunks_exact(width).enumerate() {
            let mut sum = 0.0;
            let mut rgb = DVec3::ZERO;
            for &pixel in row {
                if !pixel.is_finite() || pixel.min_element() < 0.0 {
                    return Err(HdriError::Texel(columns.len()));
                }
                peak = peak.max(pixel.max_element());
                rgb += pixel.as_dvec3();
                sum += luminance(pixel);
                columns.push(sum);
            }
            // Exact solid angle, rather than the latitude-longitude image area.
            let area = TAU / width as f64 * (cos_edges[y] - cos_edges[y + 1]);
            integral += rgb * area;
            total += sum * area;
            rows.push(total);
        }
        Ok(Self {
            dome: Arc::new(Dome {
                width,
                pixels,
                rows,
                columns,
                cos_edges,
                mean: (integral / (4.0 * PI)).as_vec3(),
                peak,
            }),
            rotation: 0.0,
            strength: 1.0,
        })
    }

    /// Read a Radiance RGBE .hdr file without an sRGB conversion.
    #[cfg(feature = "import")]
    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self, HdriError> {
        Self::read(std::io::BufReader::new(std::fs::File::open(path)?))
    }

    /// Decode Radiance RGBE .hdr file contents, for in-memory or browser use.
    #[cfg(feature = "import")]
    pub fn decode(bytes: &[u8]) -> Result<Self, HdriError> {
        Self::read(std::io::Cursor::new(bytes))
    }

    #[cfg(feature = "import")]
    fn read(reader: impl std::io::BufRead + std::io::Seek) -> Result<Self, HdriError> {
        let image = image::ImageReader::with_format(reader, image::ImageFormat::Hdr)
            .decode()?
            .into_rgb32f();
        let (width, height) = image.dimensions();
        let pixels = image.pixels().map(|p| Vec3::from_array(p.0)).collect();
        drop(image);
        Self::new(width, height, pixels)
    }

    /// Rotate the dome about world +Y in right-handed radians.
    pub fn with_rotation(mut self, radians: f32) -> Result<Self, HdriError> {
        if !radians.is_finite() {
            return Err(HdriError::Rotation);
        }
        self.rotation = (f64::from(radians) % TAU) as f32;
        Ok(self)
    }

    /// Apply a uniform radiance multiplier. The sampling distribution stays fixed.
    pub fn with_strength(mut self, strength: f32) -> Result<Self, HdriError> {
        self.strength = strength;
        if !self.is_valid() {
            return Err(HdriError::Strength);
        }
        Ok(self)
    }

    pub fn is_valid(&self) -> bool {
        self.rotation.is_finite()
            && self.strength >= 0.0
            && (self.dome.peak * self.strength).is_finite()
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.dome.width as u32, self.dome.rows.len() as u32)
    }

    /// Original linear RGB pixels before rotation or gain.
    pub fn pixels(&self) -> &[Vec3] {
        &self.dome.pixels
    }

    pub fn rotation(&self) -> f32 {
        self.rotation
    }

    pub fn strength(&self) -> f32 {
        self.strength
    }

    /// Solid-angle weighted average radiance, including the strength multiplier.
    pub fn mean(&self) -> Vec3 {
        self.dome.mean * self.strength
    }

    fn texel(&self, direction: Vec3) -> Vec3 {
        let d = direction.as_dvec3();
        let longitude = if d.x == 0.0 && d.z == 0.0 {
            0.0
        } else {
            d.x.atan2(d.z)
        };
        let u = (0.5 + (f64::from(self.rotation) - longitude) / TAU).rem_euclid(1.0);
        // atan2 retains polar detail even when the vertical component rounds to 1.
        let v = d.x.hypot(d.z).atan2(d.y) / PI;
        let h = self.dome.rows.len();
        let w = self.dome.width;
        let x = (u * w as f64) as usize % w;
        let y = ((v * h as f64) as usize).min(h - 1);
        self.dome.pixels[y * w + x]
    }

    pub fn radiance(&self, direction: Vec3) -> Vec3 {
        self.texel(direction) * self.strength
    }

    /// Evaluate both terms for multiple importance sampling with one spherical lookup.
    pub fn radiance_pdf(&self, direction: Vec3) -> (Vec3, f32) {
        let rgb = self.texel(direction);
        (rgb * self.strength, self.density(rgb))
    }

    fn density(&self, rgb: Vec3) -> f32 {
        let total = self.dome.rows[self.dome.rows.len() - 1];
        if total == 0.0 {
            return (4.0 * PI).recip() as f32;
        }
        (luminance(rgb) / total) as f32
    }

    /// Probability density per steradian matching [Self::sample].
    pub fn pdf(&self, direction: Vec3) -> f32 {
        self.density(self.texel(direction))
    }

    /// Draw a unit direction, radiance and density per steradian using two
    /// independent uniform samples. A black panorama falls back to a uniform sphere.
    pub fn sample(&self, uv: Vec2) -> (Vec3, Vec3, f32) {
        let dome = &self.dome;
        let (longitude, cosine, rgb) = if dome.peak == 0.0 {
            (
                TAU * f64::from(uv.x),
                1.0 - 2.0 * f64::from(uv.y),
                Vec3::ZERO,
            )
        } else {
            let (y, dy) = select(&dome.rows, uv.y);
            let start = y * dome.width;
            let (x, dx) = select(&dome.columns[start..start + dome.width], uv.x);
            let u = (x as f64 + dx) / dome.width as f64;
            let longitude = TAU * (0.5 - u) + f64::from(self.rotation);
            // Uniform in cos(theta) within each row, hence uniform in solid angle.
            let top = dome.cos_edges[y];
            let cosine = top + dy * (dome.cos_edges[y + 1] - top);
            (longitude, cosine, dome.pixels[start + x])
        };
        let radius = (1.0 - cosine * cosine).max(0.0).sqrt();
        let (sin, cos) = longitude.sin_cos();
        let direction = DVec3::new(radius * sin, cosine, radius * cos).as_vec3();
        (direction, rgb * self.strength, self.density(rgb))
    }
}

// Skip repeated CDF boundaries so a zero-energy texel is never selected.
fn select(cdf: &[f64], sample: f32) -> (usize, f64) {
    let total = cdf[cdf.len() - 1];
    let value = (f64::from(sample).max(0.0) * total).min(total.next_down());
    let index = cdf.partition_point(|&bound| bound <= value);
    let lower = if index == 0 { 0.0 } else { cdf[index - 1] };
    let fraction = (value - lower) / (cdf[index] - lower);
    // Avoid an exactly ambiguous direction at the seam or a pole.
    let margin = (1e-8 * cdf.len() as f64).clamp(1e-6, 0.25);
    (index, fraction.clamp(margin, 1.0 - margin))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gain_and_rotation_change_radiance_without_rebuilding_the_dome() {
        let pixels = vec![Vec3::X, Vec3::Y, Vec3::Z, Vec3::ZERO];
        let original = Hdri::new(4, 1, pixels).unwrap();
        assert_eq!(original.radiance(Vec3::X), Vec3::Y);
        assert_eq!(original.radiance(Vec3::Z), Vec3::Z);
        assert_eq!(original.radiance(-Vec3::Z), Vec3::X);
        let turned = original
            .clone()
            .with_rotation(std::f32::consts::FRAC_PI_2)
            .unwrap()
            .with_strength(3.0)
            .unwrap();
        assert!(Arc::ptr_eq(&original.dome, &turned.dome));
        assert_eq!(turned.radiance(Vec3::X), Vec3::Z * 3.0);
        assert_eq!(turned.pdf(Vec3::X), original.pdf(Vec3::Z));
        assert_eq!(turned.mean(), Vec3::splat(0.75));
    }

    #[test]
    fn uniform_and_black_domes_have_the_same_constant_solid_angle_density() {
        for color in [Vec3::ZERO, Vec3::splat(8.0)] {
            let dome = Hdri::new(8, 5, vec![color; 40]).unwrap();
            for i in 0..101 {
                let t = i as f32 / 100.0;
                let (direction, rgb, pdf) = dome.sample(Vec2::new(1.0 - t, t));
                assert!(direction.is_normalized());
                assert!((direction.y - (1.0 - 2.0 * t)).abs() < 2e-6);
                assert_eq!(rgb, color);
                assert!((pdf * std::f32::consts::TAU * 2.0 - 1.0).abs() < 1e-6);
                assert_eq!(dome.pdf(direction), pdf);
            }
        }
    }

    #[test]
    fn importance_sampling_accounts_for_area_and_luminance() {
        // Three rows have area ratio 1:2:1. The two nonzero texels have
        // radiance ratio 3:1 and thus proposal mass ratio 3:2.
        let mut pixels = vec![Vec3::ZERO; 12];
        pixels[1] = Vec3::splat(3.0);
        pixels[7] = Vec3::ONE;
        let dome = Hdri::new(4, 3, pixels)
            .unwrap()
            .with_rotation(-0.82)
            .unwrap();
        assert_eq!(dome.mean(), Vec3::splat(5.0 / 16.0));
        let mut bright = 0;
        for i in 0..1000 {
            let uv = Vec2::new((i % 101) as f32 / 100.0, (i as f32 + 0.5) / 1000.0);
            let (direction, rgb, pdf) = dome.sample(uv);
            assert_eq!(dome.radiance(direction), rgb);
            assert_eq!(dome.pdf(direction), pdf);
            assert!(pdf > 0.0);
            assert!((rgb.x / pdf - 1.25 * std::f32::consts::PI).abs() < 1e-5);
            bright += u32::from(rgb.x > 1.0);
        }
        assert_eq!(bright, 600);
    }

    #[test]
    fn isolated_polar_emitter_never_samples_empty_cells() {
        let mut pixels = vec![Vec3::ZERO; 4 * 4096];
        pixels[1] = Vec3::splat(100_000.0);
        let dome = Hdri::new(4, 4096, pixels).unwrap();
        for uv in [Vec2::ZERO, Vec2::ONE, Vec2::new(0.17, 0.05)] {
            let (direction, rgb, pdf) = dome.sample(uv);
            assert_eq!(rgb, dome.radiance(direction));
            assert!(pdf.is_finite() && pdf > 0.0);
            assert_eq!(pdf, dome.pdf(direction));
        }
        assert_eq!(dome.pdf(-Vec3::Y), 0.0);
    }

    #[test]
    fn invalid_radiance_or_gain_fails_before_rendering() {
        assert!(Hdri::new(0, 0, vec![]).is_err());
        assert!(Hdri::new(2, 2, vec![Vec3::ZERO]).is_err());
        for value in [-1.0, f32::INFINITY, f32::NAN] {
            assert!(Hdri::new(1, 1, vec![Vec3::splat(value)]).is_err());
            let dome = Hdri::new(1, 1, vec![Vec3::ONE]).unwrap();
            assert!(dome.with_strength(value).is_err());
        }
        let dome = Hdri::new(1, 1, vec![Vec3::splat(f32::MAX)]).unwrap();
        assert!(dome.clone().with_strength(2.0).is_err());
        assert!(dome.with_rotation(f32::NAN).is_err());
    }

    #[cfg(feature = "import")]
    #[test]
    fn radiance_file_decodes_above_white() {
        let mut file = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 1\n".to_vec();
        assert!(Hdri::decode(&file).is_err());
        file.extend_from_slice(&[128, 64, 32, 131]);
        let dome = Hdri::decode(&file).unwrap();
        assert_eq!(dome.dimensions(), (1, 1));
        assert_eq!(dome.pixels(), &[Vec3::new(4.0, 2.0, 1.0)]);
    }
}

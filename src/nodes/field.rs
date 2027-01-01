//! Explicit-coordinate pattern kernels. Textiles return height, warp
//! exposure and cavity occlusion from a single shared evaluation.

use super::{GraphError, Voronoi, pattern};
use crate::texture::{TextureMap, Wrap};
use glam::{Vec2, Vec3};
use std::sync::Arc;

/// Linear three-channel samples with no transfer curve or gamut clipping.
/// Signed values and values above one survive intermediate bakes. Pixels
/// are row-major with the top-left sample first.
#[derive(Clone, Debug)]
pub struct FloatTexture {
    width: u32,
    height: u32,
    pixels: Arc<Vec<Vec3>>,
    pub wrap: Wrap,
}

impl FloatTexture {
    pub fn new(width: u32, height: u32, pixels: Vec<Vec3>, wrap: Wrap) -> Result<Self, GraphError> {
        if !(1..=8192).contains(&width)
            || !(1..=8192).contains(&height)
            || pixels.len() != width as usize * height as usize
        {
            return Err(GraphError::Dimensions);
        }
        if pixels.iter().any(|v| !v.is_finite()) {
            return Err(GraphError::Parameter("float texels must be finite"));
        }
        Ok(Self {
            width,
            height,
            pixels: Arc::new(pixels),
            wrap,
        })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn pixels(&self) -> &[Vec3] {
        &self.pixels
    }

    /// Bilinear interpolation in scene-linear space at normalized coordinates.
    pub fn sample(&self, uv: Vec2) -> Vec3 {
        let taps = |x: f32, n: u32| {
            let x = match self.wrap {
                Wrap::Repeat => x - x.floor(),
                Wrap::Clamp => x.clamp(0., 1.),
                Wrap::Mirror => 1. - (x.rem_euclid(2.) - 1.).abs(),
            };
            let u = x * n as f32 - 0.5;
            let i = u.floor() as i32;
            let index = |i: i32| match self.wrap {
                Wrap::Repeat => i.rem_euclid(n as i32) as usize,
                _ => i.clamp(0, n as i32 - 1) as usize,
            };
            (index(i), index(i + 1), u - u.floor())
        };
        let (left, right, x) = taps(uv.x, self.width);
        let (top, bottom, y) = taps(uv.y, self.height);
        let row = |j| {
            let i: usize = j * self.width as usize;
            self.pixels[i + left].lerp(self.pixels[i + right], x)
        };
        row(top).lerp(row(bottom), y)
    }
}

/// Thread crossings. Tile counts divisible by the repeat give a seamless
/// textile. Plain repeats every 2 threads, basket and twill every 4,
/// five-harness satin every 5.
#[derive(Debug, Clone, Copy, Default)]
pub enum Weave {
    #[default]
    Plain,
    Basket,
    Twill,
    Satin,
}

impl Weave {
    fn warp(self, x: i32, y: i32) -> bool {
        match self {
            Self::Plain => (x + y).rem_euclid(2) == 0,
            Self::Basket => (x.div_euclid(2) + y.div_euclid(2)).rem_euclid(2) == 0,
            Self::Twill => (x - y).rem_euclid(4) < 2,
            Self::Satin => (x - 2 * y).rem_euclid(5) != 0,
        }
    }

    fn sample(self, p: Vec2, width: f32) -> Vec3 {
        let cell = p.floor().as_ivec2();
        let d = p - p.floor();
        let top = self.warp(cell.x, cell.y);
        // Extend the arch through adjacent crossings while the same yarn
        // remains on top. A satin float spans four cells.
        let yarn = |warp: bool| {
            let (along, across) = if warp { (d.y, d.x) } else { (d.x, d.y) };
            let same = |offset| {
                if warp {
                    self.warp(cell.x, cell.y + offset) == top
                } else {
                    self.warp(cell.x + offset, cell.y) == top
                }
            };
            let mut left = 0;
            let mut right = 0;
            while left < 3 && same(-left - 1) {
                left += 1;
            }
            while right < 3 && same(right + 1) {
                right += 1;
            }
            let t = (along + left as f32) / (1 + left + right) as f32;
            let arch = (std::f32::consts::PI * t).sin();
            let cross = (2. * across - 1.) / width;
            let cap = (1. - cross * cross).max(0.).sqrt();
            let level = if warp == top {
                0.48 + 0.23 * arch
            } else {
                0.25 - 0.16 * arch
            };
            if cap > 0. { level + 0.27 * cap } else { 0. }
        };
        let (a, b) = (yarn(true), yarn(false));
        let h = a.max(b);
        let warp = if a > b {
            1.
        } else if b > a {
            0.
        } else {
            0.5
        };
        Vec3::new(h, warp, 0.23 + 0.77 * h.sqrt())
    }
}

#[derive(Debug)]
pub(super) enum Field {
    Noise([u32; 2], u8, u32),
    Cells([u32; 2], u32, Voronoi),
    Checker([u32; 2]),
    Brick([u32; 2], f32),
    Textile([u32; 2], Weave, f32),
    Float(FloatTexture),
    Image(TextureMap, bool),
}

impl Field {
    pub(super) fn valid(&self) -> bool {
        let grid = |n: &[u32; 2]| n.iter().all(|i| (1..=65536).contains(i));
        match self {
            Self::Noise(n, octaves, _) => grid(n) && (1..=12).contains(octaves),
            Self::Cells(n, ..) | Self::Checker(n) => grid(n),
            Self::Brick(n, seam) => grid(n) && (0.0..1.).contains(seam),
            Self::Textile(n, _, w) => grid(n) && *w > 0. && *w <= 1.,
            Self::Float(_) => true,
            Self::Image(map, _) => map.transform.is_finite(),
        }
    }

    pub(super) fn eval(&self, uv: Vec2) -> Vec3 {
        // Fold the periodic domain before converting to integer cells,
        // including negative UVs produced by mapping nodes.
        let repeat = uv - uv.floor();
        let grid = |n: [u32; 2]| repeat * Vec2::new(n[0] as f32, n[1] as f32);
        match self {
            Self::Noise(n, octaves, seed) => {
                Vec3::splat(pattern::noise(repeat, *n, *octaves, *seed))
            }
            Self::Cells(n, seed, mode) => Vec3::splat(pattern::voronoi(repeat, *n, *seed, *mode)),
            Self::Checker(n) => {
                let p = grid(*n).floor().as_uvec2();
                Vec3::splat(((p.x + p.y) & 1) as f32)
            }
            Self::Brick(n, mortar) => {
                let mut p = grid(*n);
                p.x += 0.5 * ((p.y.floor() as u32) & 1) as f32;
                let d = (p - p.floor() - Vec2::splat(0.5)).abs().max_element();
                Vec3::splat(if d <= 0.5 * (1. - mortar) { 1. } else { 0. })
            }
            Self::Textile(n, style, width) => style.sample(grid(*n), *width),
            Self::Float(texture) => texture.sample(uv),
            Self::Image(map, true) => map.sample_color(uv),
            Self::Image(map, false) => map.sample_data(uv),
        }
    }
}

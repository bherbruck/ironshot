use super::SurfaceError;
use crate::{
    Frame, Lighting,
    tracking::composite::{blend, sample},
};
use glam::{Vec2, vec2};

/// Piecewise-affine warp from the unit square to pixel coordinates.
/// Vertices are row-major, cells split from top left to bottom right.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceMesh {
    pub(super) grid: [usize; 2],
    pub(super) vertices: Vec<Vec2>,
}

/// One row of the linear map from mesh vertices to a material point.
#[derive(Clone, Copy)]
pub(super) struct Row {
    pub index: [usize; 3],
    pub weight: [f32; 3],
}

impl Row {
    pub fn new([w, h]: [usize; 2], uv: Vec2) -> Self {
        let p = uv * vec2((w - 1) as f32, (h - 1) as f32);
        let x = (p.x as usize).min(w - 2);
        let y = (p.y as usize).min(h - 2);
        let i = y * w + x;
        let f = p - vec2(x as f32, y as f32);
        if f.x >= f.y {
            Self {
                index: [i, i + 1, i + w + 1],
                weight: [1. - f.x, f.x - f.y, f.y],
            }
        } else {
            Self {
                index: [i, i + w + 1, i + w],
                weight: [1. - f.y, f.x, f.y - f.x],
            }
        }
    }

    pub fn at(self, v: &[Vec2]) -> Vec2 {
        let [a, b, c] = self.index;
        let [x, y, z] = self.weight;
        v[a] * x + v[b] * y + v[c] * z
    }
}

struct Triangle {
    a: Vec2,
    bx: Vec2,
    by: Vec2,
    uv: [Vec2; 3],
    lo: Vec2,
    hi: Vec2,
}

impl Triangle {
    fn map(&self, p: Vec2) -> Option<Vec2> {
        let v = p - self.a;
        let x = v.dot(self.bx);
        let y = v.dot(self.by);
        let z = 1. - x - y;
        if x.min(y).min(z) < -1e-5 {
            return None;
        }
        Some(self.uv[0] * z + self.uv[1] * x + self.uv[2] * y)
    }
}

impl SurfaceMesh {
    /// Check that triangles face forward and the boundary is a simple polygon.
    /// Each grid dimension counts vertices and must be in 2..=9.
    pub fn new(grid: [usize; 2], vertices: Vec<Vec2>) -> Result<Self, SurfaceError> {
        let [w, h] = grid;
        if !grid.iter().all(|v| (2..=9).contains(v))
            || vertices.len() != w * h
            || vertices
                .iter()
                .any(|p| !p.is_finite() || p.abs().max_element() > 65536.)
        {
            return Err(SurfaceError::InvalidMesh);
        }
        let mesh = Self { grid, vertices };
        if mesh.triangles().any(|t| mesh.area(t) < 1e-3) {
            return Err(SurfaceError::InvalidMesh);
        }
        // Positive Jacobians plus a simple boundary exclude multiply-covered
        // interiors, including meshes wrapped more than once around a center.
        let perimeter: Vec<_> = (0..w - 1)
            .chain((0..h - 1).map(|y| y * w + w - 1))
            .chain((1..w).rev().map(|x| (h - 1) * w + x))
            .chain((1..h).rev().map(|y| y * w))
            .map(|i| mesh.vertices[i].as_dvec2())
            .collect();
        let count = perimeter.len();
        for i in 0..count {
            let a = perimeter[i];
            let b = perimeter[(i + 1) % count];
            for j in i + 2..count {
                if i == 0 && j == count - 1 {
                    continue;
                }
                let c = perimeter[j];
                let d = perimeter[(j + 1) % count];
                if a.max(b).cmplt(c.min(d)).any() || c.max(d).cmplt(a.min(b)).any() {
                    continue;
                }
                if (b - a).perp_dot(c - a) * (b - a).perp_dot(d - a) <= 0.
                    && (d - c).perp_dot(a - c) * (d - c).perp_dot(b - c) <= 0.
                {
                    return Err(SurfaceError::InvalidMesh);
                }
            }
        }
        Ok(mesh)
    }

    pub fn grid(&self) -> [usize; 2] {
        self.grid
    }
    pub fn vertices(&self) -> &[Vec2] {
        &self.vertices
    }

    /// Index triples, clockwise in image coordinates.
    pub fn triangles(&self) -> impl Iterator<Item = [usize; 3]> {
        let [w, h] = self.grid;
        (0..(h - 1) * (w - 1)).flat_map(move |k| {
            let i = k + k / (w - 1);
            [[i, i + 1, i + w + 1], [i, i + w + 1, i + w]]
        })
    }

    pub(super) fn area(&self, t: [usize; 3]) -> f32 {
        let [a, b, c] = t.map(|i| self.vertices[i]);
        (b - a).perp_dot(c - a)
    }

    /// Attach a pin to the same material point throughout the sequence.
    pub fn position(&self, uv: Vec2) -> Option<Vec2> {
        (uv.is_finite() && uv.min_element() >= 0. && uv.max_element() <= 1.)
            .then(|| Row::new(self.grid, uv).at(&self.vertices))
    }

    fn inverse(&self, t: [usize; 3]) -> Triangle {
        let [w, h] = self.grid;
        let [a, b, c] = t.map(|i| self.vertices[i]);
        let uv = t.map(|i| {
            vec2(
                (i % w) as f32 / (w - 1) as f32,
                (i / w) as f32 / (h - 1) as f32,
            )
        });
        Triangle {
            a,
            bx: (a - c).perp() / self.area(t),
            by: (b - a).perp() / self.area(t),
            uv,
            lo: a.min(b).min(c),
            hi: a.max(b).max(c),
        }
    }

    /// Convert a click on the deformed surface back to a material point.
    pub fn uv(&self, p: Vec2) -> Option<Vec2> {
        if !p.is_finite() {
            return None;
        }
        self.triangles()
            .find_map(|t| self.inverse(t).map(p))
            .map(|v| v.clamp(Vec2::ZERO, Vec2::ONE))
    }

    /// Flatten the tracked region into a reusable straight-alpha texture.
    /// The destination dimensions set the sampling resolution. Pixels outside
    /// the plate are transparent. The result carries no scene geometry.
    pub fn extract(&self, plate: &Frame, texture: &mut Frame, lighting: &Lighting) {
        texture.rgba.fill(0);
        texture.linear.fill(glam::Vec3::ZERO);
        texture.depth.fill(f32::INFINITY);
        texture.faces.fill(0);
        texture.ids.fill(0);
        let size = vec2(plate.width as f32, plate.height as f32);
        let output = vec2(texture.width as f32, texture.height as f32);
        for y in 0..texture.height {
            for x in 0..texture.width {
                let uv = (vec2(x as f32, y as f32) + 0.5) / output;
                let p = Row::new(self.grid, uv).at(&self.vertices);
                if p.cmpge(Vec2::ZERO).all() && p.cmplt(size).all() {
                    blend(texture, y * texture.width + x, sample(plate, p), lighting);
                }
            }
        }
    }

    /// Warp a straight-alpha decal into the plate using linear RGB.
    /// Set the lighting tone map to Clip and exposure to zero for sRGB.
    pub fn composite(
        &self,
        plate: &mut Frame,
        decal: &Frame,
        opacity: f32,
        lighting: &Lighting,
    ) -> Result<(), SurfaceError> {
        self.composite_masked(plate, decal, opacity, lighting, None)
    }

    /// Optional full-resolution plate matte. 0 protects the foreground,
    /// 255 applies the decal normally. Depth and picking are preserved.
    pub fn composite_masked(
        &self,
        plate: &mut Frame,
        decal: &Frame,
        opacity: f32,
        lighting: &Lighting,
        visibility: Option<&[u8]>,
    ) -> Result<(), SurfaceError> {
        if !(0.0..=1.0).contains(&opacity)
            || visibility.is_some_and(|m| m.len() != plate.width * plate.height)
        {
            return Err(SurfaceError::InvalidComposite);
        }
        let triangles: Vec<_> = self.triangles().map(|t| self.inverse(t)).collect();
        let size = vec2(decal.width as f32, decal.height as f32);
        // Resolve subpixel coverage once per pixel, even on shared edges.
        // The UV centroid gives a single bilinear texture lookup per pixel.
        let mut row = vec![(0u8, Vec2::ZERO); plate.width];
        for y in 0..plate.height {
            let (mut start, mut end) = (plate.width, 0);
            for tri in &triangles {
                if tri.lo.y >= y as f32 + 1. || tri.hi.y <= y as f32 {
                    continue;
                }
                let x0 = (tri.lo.x as usize).min(plate.width);
                let x1 = (tri.hi.x.ceil() as usize).min(plate.width);
                start = start.min(x0);
                end = end.max(x1);
                for (x, (hits, uv)) in row.iter_mut().enumerate().take(x1).skip(x0) {
                    for k in 0..4 {
                        let p = vec2(
                            x as f32 + 0.25 + (k % 2) as f32 * 0.5,
                            y as f32 + 0.25 + (k / 2) as f32 * 0.5,
                        );
                        if *hits & (1 << k) == 0
                            && let Some(q) = tri.map(p)
                        {
                            *hits |= 1 << k;
                            *uv += q;
                        }
                    }
                }
            }
            for (x, slot) in row.iter_mut().enumerate().take(end).skip(start) {
                let (hits, uv) = std::mem::take(slot);
                if hits == 0 {
                    continue;
                }
                let count = hits.count_ones() as f32;
                let i = y * plate.width + x;
                let alpha = opacity * visibility.map_or(1., |m| m[i] as f32 / 255.) * count * 0.25;
                if alpha > 0. {
                    blend(plate, i, sample(decal, size * uv / count) * alpha, lighting);
                }
            }
        }
        Ok(())
    }
}

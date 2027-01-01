//! Piecewise projective UVs over the track's TL–BR triangulation. A depth
//! sheet instead uses affine UVs and resolves competing faces in screen space.
mod cloth;
mod grid;
mod print;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use cloth::Cloth;
use grid::Grid;
use ironshot::glam::{DMat2, DVec2, DVec3, Vec2, Vec3};
pub(crate) use print::Print;
use serde_json::Value;

pub(super) fn validate(track: &Value) -> Result<()> {
    grid::validate(track)
}

#[derive(Clone, Copy)]
struct Vertex {
    position: DVec2,
    tex: DVec3,
    depth: f64,
}

struct Triangle {
    origin: Vertex,
    inverse: DMat2,
    tex_delta: [DVec3; 2],
    depth_delta: DVec2,
    front: bool,
}

impl Triangle {
    fn new([a, b, c]: [Vertex; 3]) -> Option<Self> {
        let basis = DMat2::from_cols(b.position - a.position, c.position - a.position);
        let area = basis.determinant();
        if area == 0. {
            return None;
        }
        Some(Self {
            origin: a,
            inverse: basis.inverse(),
            tex_delta: [b.tex - a.tex, c.tex - a.tex],
            depth_delta: DVec2::new(b.depth - a.depth, c.depth - a.depth),
            front: area > 0.,
        })
    }

    fn texture(&self, local: DVec2) -> DVec3 {
        self.tex_delta[0] * local.x + self.tex_delta[1] * local.y
    }

    // Derivative of homogeneous UV after division by its interpolated weight.
    fn derivatives(&self, uv: DVec2, denominator: f64) -> [DVec2; 2] {
        [self.inverse.x_axis, self.inverse.y_axis].map(|axis| {
            let delta = self.texture(axis);
            (delta.truncate() - uv * delta.z) / denominator
        })
    }
}

struct Hit<'a> {
    face: &'a Triangle,
    tex: DVec3,
}

impl Hit<'_> {
    fn footprint(&self, uv: DVec2) -> f32 {
        let [dx, dy] = self.face.derivatives(uv, self.tex.z);
        dx.length_squared().max(dy.length_squared()).sqrt() as f32
    }

    fn uv(&self) -> DVec2 {
        (self.tex.truncate() / self.tex.z).clamp(DVec2::ZERO, DVec2::ONE)
    }
}

// A uniform index avoids searching all 512 triangles for every texel.
// Insertion order within each bin defines the tie break for equal depths.
struct Bins {
    lower: DVec2,
    upper: DVec2,
    scale: DVec2,
    axis: usize,
    bins: Vec<Vec<u16>>,
}

impl Bins {
    fn new(vertices: &[Vertex], axis: usize) -> Self {
        let mut lower = vertices[0].position;
        let mut upper = lower;
        for p in vertices {
            lower = lower.min(p.position);
            upper = upper.max(p.position);
        }
        let scale = axis as f64 / (upper - lower).max(DVec2::splat(1. / 256.));
        Self {
            lower,
            upper,
            scale,
            axis,
            bins: vec![Vec::new(); axis * axis],
        }
    }

    fn tile(&self, p: DVec2) -> [usize; 2] {
        ((p - self.lower) * self.scale)
            .to_array()
            .map(|v| (v as usize).min(self.axis - 1))
    }

    fn insert(&mut self, index: usize, [a, b, c]: [Vertex; 3]) {
        let [x0, y0] = self.tile(a.position.min(b.position).min(c.position));
        let [x1, y1] = self.tile(a.position.max(b.position).max(c.position));
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.bins[y * self.axis + x].push(index as u16);
            }
        }
    }
}

pub(crate) struct Map {
    #[cfg(not(target_arch = "wasm32"))]
    grid: Grid,
    #[cfg(not(target_arch = "wasm32"))]
    vertices: Vec<Vertex>,
    faces: Vec<Triangle>,
    bins: Bins,
    folded: bool,
    cloth: Option<Cloth>,
}

impl Map {
    pub(super) fn new(track: &Value, index: usize, phase: f64, deformation: f64) -> Result<Self> {
        ensure!(
            (0.0..=1.).contains(&phase) && (0.0..=1.).contains(&deformation),
            "invalid surface interpolation or deformation"
        );
        let grid = Grid::new(track)?;
        let frames = track["frames"]
            .as_array()
            .context("missing surface frames")?;
        ensure!(index < frames.len(), "surface frame out of range");
        let next = index + usize::from(phase != 0.);
        ensure!(next < frames.len(), "missing next surface frame");
        let mut points = grid.points(&frames[index]["vertices"])?;
        if next != index {
            for (p, q) in points
                .iter_mut()
                .zip(grid.points(&frames[next]["vertices"])?)
            {
                *p += (q - *p) * phase;
            }
        }
        let depths = if let Some(data) = track.get("depths") {
            let mut z = grid.depths(&data[index])?;
            if next != index {
                for (a, b) in z.iter_mut().zip(grid.depths(&data[next])?) {
                    *a += (b - *a) * phase;
                }
            }
            Some(z)
        } else {
            None
        };
        let folded = depths.is_some();
        let perspective = if folded {
            DVec2::ZERO
        } else {
            grid.embedded(&points)?;
            grid.perspective(&points)?
        };
        let vertices: Vec<_> = points
            .into_iter()
            .enumerate()
            .map(|(k, p)| {
                // Track pixels index centers at zero. The canvas instead starts
                // at the edge, with the first center at (0.5, 0.5).
                let position = p.map(|v| {
                    let tick = if folded {
                        (v * 256.).round_ties_even()
                    } else {
                        (v * 256. + 0.5).floor()
                    };
                    tick / 256. + 0.5
                });
                let uv = grid.uv(k);
                let tex = uv.extend(1.) / (1. + perspective.dot(uv));
                Vertex {
                    position,
                    tex,
                    depth: depths.as_ref().map_or(0., |z| z[k]),
                }
            })
            .collect();
        if depths.is_none_or(|z| (phase == 0. || phase == 1.) && z.iter().all(|&d| d == z[0])) {
            grid.embedded(&vertices.iter().map(|v| v.position).collect::<Vec<_>>())?;
        }
        let mut bins = Bins::new(&vertices, grid.axis());
        let mut faces = Vec::new();
        for tri in grid.triangles() {
            let triangle = tri.map(|i| vertices[i]);
            if let Some(face) = Triangle::new(triangle) {
                bins.insert(faces.len(), triangle);
                faces.push(face);
            }
        }
        let cloth = track
            .get("cloth")
            .map(|c| Cloth::new(c, index, next, phase, deformation))
            .transpose()?;
        Ok(Self {
            #[cfg(not(target_arch = "wasm32"))]
            grid,
            #[cfg(not(target_arch = "wasm32"))]
            vertices,
            faces,
            bins,
            folded,
            cloth,
        })
    }

    pub(super) fn bounds(&self) -> [Vec2; 2] {
        [self.bins.lower.as_vec2(), self.bins.upper.as_vec2()]
    }

    fn hit(&self, p: DVec2) -> Option<Hit<'_>> {
        if !p.cmpge(self.bins.lower).all() || !p.cmple(self.bins.upper).all() {
            return None;
        }
        let [x, y] = self.bins.tile(p);
        let mut nearest = f64::NEG_INFINITY;
        let mut hit = None;
        for &index in &self.bins.bins[y * self.bins.axis + x] {
            let face = &self.faces[usize::from(index)];
            let uv = face.inverse * (p - face.origin.position);
            if uv.min_element() < -1e-8 || uv.x + uv.y > 1. + 1e-8 {
                continue;
            }
            let depth = face.origin.depth + face.depth_delta.dot(uv);
            if depth < nearest {
                continue;
            }
            nearest = depth;
            // A nearer back face hides ink behind it but has no ink itself.
            hit = face.front.then(|| Hit {
                face,
                tex: face.origin.tex + face.texture(uv),
            });
            if !self.folded {
                break;
            }
        }
        hit
    }

    /// Returns the artwork UV and the linear gain, sheen and coverage.
    pub(super) fn resolve(&self, p: Vec2) -> Option<(Vec2, Vec3)> {
        let hit = self.hit(p.as_dvec2())?;
        let uv = hit.uv();
        Some(match &self.cloth {
            Some(cloth) => cloth.resolve(uv, hit.footprint(uv)),
            None => (uv.as_vec2(), Vec3::new(1., 0., 1.)),
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn project(&self, uv: [f64; 2]) -> Option<[f64; 2]> {
        let mut uv = DVec2::from(uv);
        if !uv.is_finite() || uv.min_element() < 0. || uv.max_element() > 1. {
            return None;
        }
        if let Some(cloth) = &self.cloth {
            uv = cloth.unwarp(uv)?;
        }
        let mut sum = DVec2::ZERO;
        let mut total = 0.;
        for (i, weight) in self.grid.weights(uv) {
            let p = self.vertices[i];
            let w = weight / p.tex.z;
            sum += p.position * w;
            total += w;
        }
        let point = sum / total;
        if self.folded {
            // A barycentric sum on the outer edge can miss the exact snapped
            // box by a last bit. Clamp just the lookup, retaining the position.
            let sample = self.hit(point.clamp(self.bins.lower, self.bins.upper))?;
            if (sample.uv() - uv).abs().max_element() > 1e-6 {
                return None;
            }
        }
        Some(point.to_array())
    }
}

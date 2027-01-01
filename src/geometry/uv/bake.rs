//! Conservative gutter filling at texture sample centers.
use super::{DVec2, DVec3, GeometryError, Invalid, UvAtlas, Vec3};
use crate::texture::Texture;

const ROWS: usize = 32;

struct Triangle {
    points: [DVec2; 3],
    min: [usize; 2],
    end: [usize; 2],
}

#[derive(Clone, Copy)]
struct Sample {
    face: usize,
    distance: f64,
    weights: Vec3,
}

impl UvAtlas {
    /// Bake one RGBA8 sample at each covered texel center, extending colors
    /// into gutters from the nearest edge of an island. The callback receives
    /// the original triangle index and barycentric weights in source order.
    /// Use these to interpolate source positions, normals or old texture UVs.
    /// Unused texels are transparent black. No color conversion is applied.
    pub fn bake_rgba8(
        &self,
        mut shade: impl FnMut(usize, Vec3) -> [u8; 4],
    ) -> Result<Texture, GeometryError> {
        let options = self.options;
        let size = options.size();
        let width = options.width as usize;
        let height = options.height as usize;
        let radius = f64::from(options.padding);
        let uv = self.mesh.uvs().ok_or(Invalid("missing atlas UVs"))?;
        let mut triangles = Vec::with_capacity(self.mesh.indices().len());
        for tri in self.mesh.indices() {
            let points = tri.map(|i| uv[i as usize].as_dvec2() * size);
            let [a, b, c] = points;
            if (b - a).perp_dot(c - a) <= 0. {
                return Err(Invalid("invalid atlas triangle"));
            }
            let min = (a.min(b).min(c) - DVec2::splat(radius)).clamp(DVec2::ZERO, size);
            let end = (a.max(b).max(c) + DVec2::splat(radius)).clamp(DVec2::ZERO, size);
            triangles.push(Triangle {
                points,
                min: min.to_array().map(|x| x as usize),
                end: end.ceil().to_array().map(|x| x as usize),
            });
        }
        let mut order: Vec<_> = (0..triangles.len()).collect();
        order.sort_unstable_by_key(|&i| (triangles[i].min[1], i));
        let mut pending = order.into_iter().peekable();
        let mut active = Vec::new();
        let mut bytes = vec![0; 4 * width * height];
        let empty = Sample {
            face: usize::MAX,
            distance: f64::INFINITY,
            weights: Vec3::ZERO,
        };
        let mut samples = vec![empty; width * height.min(ROWS)];
        for top in (0..height).step_by(ROWS) {
            let bottom = (top + ROWS).min(height);
            let samples = &mut samples[..width * (bottom - top)];
            samples.fill(empty);
            active.retain(|&i: &usize| triangles[i].end[1] > top);
            while let Some(i) = pending.next_if(|&i| triangles[i].min[1] < bottom) {
                active.push(i);
            }
            for &face in &active {
                let tri = &triangles[face];
                for y in tri.min[1].max(top)..tri.end[1].min(bottom) {
                    let offset = (y - top) * width;
                    for x in tri.min[0]..tri.end[0] {
                        let pixel = &mut samples[offset + x];
                        if pixel.distance == 0. && pixel.face < face {
                            continue;
                        }
                        let point = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
                        let (d, weights) = closest(point, tri.points);
                        if d <= radius * radius
                            && (d < pixel.distance || (d == pixel.distance && face < pixel.face))
                        {
                            *pixel = Sample {
                                face,
                                distance: d,
                                weights: weights.as_vec3(),
                            };
                        }
                    }
                }
            }
            for (sample, rgba) in samples
                .iter()
                .zip(bytes[4 * top * width..].as_chunks_mut::<4>().0)
            {
                if sample.face != usize::MAX {
                    rgba.copy_from_slice(&shade(sample.face, sample.weights));
                }
            }
        }
        Texture::from_rgba8(options.width, options.height, bytes)
            .map_err(|_| Invalid("invalid baked texture size"))
    }
}

// Distance squared to the triangle and weights at its closest point.
fn closest(p: DVec2, [a, b, c]: [DVec2; 3]) -> (f64, DVec3) {
    let cross = DVec3::new(
        (b - p).perp_dot(c - p),
        (c - p).perp_dot(a - p),
        (a - p).perp_dot(b - p),
    );
    if cross.min_element() >= 0. {
        return (0., cross / cross.element_sum());
    }
    let mut best = (f64::INFINITY, DVec3::ZERO);
    let basis = [DVec3::X, DVec3::Y, DVec3::Z];
    for (i, (u, v)) in [(a, b), (b, c), (c, a)].into_iter().enumerate() {
        let edge = v - u;
        let t = ((p - u).dot(edge) / edge.length_squared()).clamp(0., 1.);
        let d = p.distance_squared(u + t * edge);
        if d < best.0 {
            best = (d, basis[i].lerp(basis[(i + 1) % 3], t));
        }
    }
    best
}

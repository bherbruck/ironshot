use super::{Cell, Solver, WaterError};
use crate::{
    Mesh, geometry,
    texture::{Texture, TextureMap, Wrap},
};
use glam::{Quat, Vec2, Vec3, vec2, vec3};

#[derive(Clone, Copy)]
struct Vertex {
    point: Vec3,
    normal: Vec3,
    uv: Vec2,
    depth: f32,
}

#[derive(Default)]
struct Surface {
    points: Vec<Vec3>,
    normals: Vec<Vec3>,
    uvs: Vec<Vec2>,
    faces: Vec<[u32; 3]>,
}

impl Surface {
    fn add(&mut self, v: Vertex) -> u32 {
        self.points.push(v.point);
        self.normals.push(v.normal);
        self.uvs.push(v.uv);
        (self.points.len() - 1) as u32
    }

    fn finish(self) -> Result<Option<Mesh>, WaterError> {
        if self.faces.is_empty() {
            return Ok(None);
        }
        Ok(Some(
            Mesh::new(self.points, self.faces)?
                .with_normals(self.normals)?
                .with_uvs(self.uvs)?,
        ))
    }
}

impl Solver<'_> {
    /// Smooth bed with UVs registered to the wetness map. Vertices lie at
    /// cell centres, half a cell inside the simulation boundary.
    pub fn bed_mesh(&self) -> Result<Mesh, WaterError> {
        self.grid(None)?.ok_or(crate::MeshError::Empty.into())
    }

    /// Open surface clipped at a mobile depth in metres. The retained
    /// coating is represented by [Self::wetness_map], not a second mesh.
    pub fn surface_mesh(&self, min_depth: f32) -> Result<Option<Mesh>, WaterError> {
        if !min_depth.is_finite() || min_depth < 0. {
            return Err(WaterError::Settings);
        }
        self.grid(Some(min_depth))
    }

    fn grid(&self, threshold: Option<f32>) -> Result<Option<Mesh>, WaterError> {
        let s = self.spec;
        let w = s.width();
        let size = vec2(w as f32, s.cells[1] as f32);
        let depth = threshold.unwrap_or(-1.);
        let height = |i| {
            if threshold.is_none() {
                s.bottom(i)
            } else {
                s.bottom(i) + self.cells[i].film + self.cells[i].depth
            }
        };
        let vertex = |i: usize| {
            let p = s.point(i);
            let h = height(i);
            let neighbor = |k: usize| {
                if self.cells[k].depth > depth {
                    height(k)
                } else {
                    h
                }
            };
            let left = if i.is_multiple_of(w) {
                h
            } else {
                neighbor(i - 1)
            };
            let right = if i % w == w - 1 { h } else { neighbor(i + 1) };
            let back = if i < w { h } else { neighbor(i - w) };
            let front = if i + w >= self.cells.len() {
                h
            } else {
                neighbor(i + w)
            };
            Vertex {
                point: vec3(p.x, h, p.y),
                normal: vec3(left - right, 2. * s.spacing, back - front).normalize(),
                uv: (vec2((i % w) as f32, (i / w) as f32) + 0.5) / size,
                depth: self.cells[i].depth,
            }
        };
        let mut surface = Surface::default();
        let mut indices = vec![u32::MAX; self.cells.len()];
        for (i, c) in self.cells.iter().enumerate() {
            if c.depth > depth {
                indices[i] = surface.add(vertex(i));
            }
        }
        for z in 0..usize::from(s.cells[1]) - 1 {
            for x in 0..w - 1 {
                let a = z * w + x;
                for face in [[a, a + w, a + 1], [a + 1, a + w, a + w + 1]] {
                    let ids = face.map(|i| indices[i]);
                    if !ids.contains(&u32::MAX) {
                        surface.faces.push(ids);
                        continue;
                    }
                    if ids == [u32::MAX; 3] {
                        continue;
                    }
                    // Clip the triangle against the interpolated shoreline.
                    let mut polygon = [0; 4];
                    let mut n = 0;
                    for j in 0..3 {
                        let k = (j + 1) % 3;
                        if ids[j] != u32::MAX {
                            polygon[n] = ids[j];
                            n += 1;
                        }
                        if (ids[j] == u32::MAX) != (ids[k] == u32::MAX) {
                            let (wet, dry) = if ids[j] == u32::MAX { (k, j) } else { (j, k) };
                            let a = vertex(face[wet]);
                            let mut b = vertex(face[dry]);
                            // Dry cells have zero depth even high above the
                            // waterline. Extend the wet level horizontally
                            // to intersect the slope instead of climbing it.
                            if b.depth == 0. && b.point.y > a.point.y {
                                b.depth = a.point.y - b.point.y;
                                b.point.y = a.point.y;
                            }
                            let t = (a.depth - depth) / (a.depth - b.depth);
                            polygon[n] = surface.add(Vertex {
                                point: a.point.lerp(b.point, t),
                                uv: a.uv.lerp(b.uv, t),
                                normal: a.normal,
                                depth,
                            });
                            n += 1;
                        }
                    }
                    for i in 2..n {
                        let face = [polygon[0], polygon[i - 1], polygon[i]];
                        let [a, b, c] = face.map(|index| surface.points[index as usize]);
                        // At a threshold exactly equal to the dry vertex,
                        // both adjacent intersections can coincide.
                        if (b - a).cross(c - a).y > 0. {
                            surface.faces.push(face);
                        }
                    }
                }
            }
        }
        surface.finish()
    }

    /// One mesh for all droplets. Each sphere stretches along its velocity
    /// while preserving the volume of the corresponding ellipsoid.
    pub fn spray_mesh(&self) -> Result<Option<Mesh>, WaterError> {
        if self.drops.is_empty() {
            return Ok(None);
        }
        let unit = geometry::sphere(1., 8, 6)?;
        let mut surface = Surface::default();
        for drop in &self.drops {
            let start = surface.points.len() as u32;
            let stretch = 1. + (0.25 * drop.velocity.length()).min(1.8);
            let transverse = 1. / stretch.sqrt();
            let scale = vec3(transverse, stretch, transverse) * drop.radius();
            let direction = drop.velocity.try_normalize().unwrap_or(Vec3::Y);
            let rotation = Quat::from_rotation_arc(Vec3::Y, direction);
            for &p in unit.positions() {
                surface.add(Vertex {
                    point: drop.position + rotation * (p * scale),
                    normal: rotation * (p / scale).normalize(),
                    uv: Vec2::ZERO,
                    depth: 0.,
                });
            }
            surface
                .faces
                .extend(unit.indices().iter().map(|tri| tri.map(|i| i + start)));
        }
        surface.finish()
    }

    /// Surface saturation, including absorbed water, from zero to one.
    pub fn wetness(&self, cell: Cell) -> f32 {
        let film = self.spec.film;
        if cell.depth > 1e-6 {
            return 1.;
        }
        let a = cell.absorbed / film.capacity.max(1e-9);
        let b = cell.film / film.retention.max(1e-9);
        (1. - (1. - a) * (1. - b)).clamp(0., 1.)
    }

    /// Linear grayscale texture, suitable for a material blend mask.
    pub fn wetness_map(&self) -> Result<TextureMap, WaterError> {
        self.map(|c| self.wetness(c))
    }

    /// Linear grayscale texture of the surviving foam concentration.
    pub fn foam_map(&self) -> Result<TextureMap, WaterError> {
        self.map(Cell::foam_fraction)
    }

    fn map(&self, read: impl Fn(Cell) -> f32) -> Result<TextureMap, WaterError> {
        let [w, h] = self.spec.cells;
        let mut data = Vec::with_capacity(self.cells.len() * 4);
        for &c in &self.cells {
            let v = (read(c) * 255.).round() as u8;
            data.extend([v, v, v, 255]);
        }
        let texture = Texture::from_rgba8(w.into(), h.into(), data)?;
        Ok(TextureMap {
            wrap_u: Wrap::Clamp,
            wrap_v: Wrap::Clamp,
            ..TextureMap::new(texture)
        })
    }
}

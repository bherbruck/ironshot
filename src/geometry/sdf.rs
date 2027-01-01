//! Negative-inside signed distance fields and bounded CSG meshing.
//! Adapted from Bloodshot's `sdf3d` and `sdf3d_mesh`. Each Cartesian
//! cell uses the same six tetrahedra and shares vertices along grid edges.
//!
//! ```
//! use ironshot::{geometry::sdf::{Sdf, Grid}, glam::Vec3};
//! let block = Sdf::rounded_box(Vec3::ZERO, Vec3::ONE, 0.15)?;
//! let bore = Sdf::cylinder(-Vec3::Y * 2., Vec3::Y * 2., 0.35)?;
//! let grid = Grid::new(Vec3::splat(-1.2), Vec3::splat(1.2), [24; 3]);
//! let part = block.smooth_difference(bore, 0.12)?.mesh(grid)?;
//! assert!(!part.indices().is_empty());
//! # Ok::<(), ironshot::geometry::GeometryError>(())
//! ```

mod sculpt;
mod sparse;
pub use sculpt::{Brush, BrushMode, Sculpt};
pub use sparse::{SparseMesh, SparseMesher, SparseOptions, SparsePlan, SparseStats};

use super::{GeometryError, Invalid, Mesh, Vec3, positive, vec2, vec3};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use std::{collections::HashMap, sync::Arc};

/// Uniform sample domain. Leave a margin between the solid and every
/// boundary. [`Sdf::mesh`] accepts at most 4,194,304 cells. For larger
/// grids, [`Sdf::mesh_sparse`] supports up to 1,024 cells per axis.
#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub min: Vec3,
    pub max: Vec3,
    pub cells: [u32; 3],
    pub max_triangles: u32,
}

impl Grid {
    pub fn new(min: Vec3, max: Vec3, cells: [u32; 3]) -> Self {
        Self {
            min,
            max,
            cells,
            max_triangles: 524_288,
        }
    }
}

/// A reusable field. Negative values are inside the solid.
#[derive(Clone)]
pub struct Sdf(Arc<dyn Fn(Vec3) -> f32 + Send + Sync>);

fn finite(points: &[Vec3]) -> Result<(), GeometryError> {
    if points.iter().all(|p| p.is_finite()) {
        Ok(())
    } else {
        Err(Invalid("field coordinates must be finite"))
    }
}

fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    let h = (1. - (a - b).abs() / k).max(0.);
    a.min(b) - h * h * h * (k / 6.)
}

impl Sdf {
    /// Supply a deterministic scalar field for custom primitives.
    pub fn new(field: impl Fn(Vec3) -> f32 + Send + Sync + 'static) -> Self {
        Self(Arc::new(field))
    }

    pub fn distance(&self, p: Vec3) -> f32 {
        (self.0)(p)
    }

    pub fn sphere(center: Vec3, radius: f32) -> Result<Self, GeometryError> {
        finite(&[center])?;
        positive(&[radius])?;
        Ok(Self::new(move |p| p.distance(center) - radius))
    }

    /// Axis-aligned box with outer half-extents and an inward fillet.
    /// Use zero radius for sharp corners.
    pub fn rounded_box(center: Vec3, half: Vec3, radius: f32) -> Result<Self, GeometryError> {
        finite(&[center])?;
        positive(&half.to_array())?;
        if !(0.0..=half.min_element()).contains(&radius) {
            return Err(Invalid("fillet must fit inside the box"));
        }
        let core = half - Vec3::splat(radius);
        Ok(Self::new(move |p| {
            let q = (p - center).abs() - core;
            q.max(Vec3::ZERO).length() + q.max_element().min(0.) - radius
        }))
    }

    pub fn capsule(a: Vec3, b: Vec3, radius: f32) -> Result<Self, GeometryError> {
        finite(&[a, b])?;
        positive(&[radius])?;
        let ab = b - a;
        if a == b {
            return Self::sphere(a, radius);
        }
        let scale = ab.length_squared().recip();
        Ok(Self::new(move |p| {
            let offset = p - a;
            let t = (offset.dot(ab) * scale).clamp(0., 1.);
            (offset - t * ab).length() - radius
        }))
    }

    /// A solid cylinder with flat end caps centered at a and b.
    pub fn cylinder(a: Vec3, b: Vec3, radius: f32) -> Result<Self, GeometryError> {
        finite(&[a, b])?;
        let length = a.distance(b);
        positive(&[radius, length])?;
        let axis = (b - a) / length;
        Ok(Self::new(move |p| {
            let offset = p - a;
            let z = offset.dot(axis);
            let radial = (offset - z * axis).length() - radius;
            let q = vec2(radial, (-z).max(z - length));
            q.max(glam::Vec2::ZERO).length() + q.max_element().min(0.)
        }))
    }

    pub fn torus(center: Vec3, axis: Vec3, major: f32, minor: f32) -> Result<Self, GeometryError> {
        finite(&[center])?;
        positive(&[major, minor])?;
        let axis = axis
            .try_normalize()
            .ok_or(Invalid("torus axis must be nonzero and finite"))?;
        Ok(Self::new(move |p| {
            let offset = p - center;
            let h = offset.dot(axis);
            vec2((offset - h * axis).length() - major, h).length() - minor
        }))
    }

    /// The half-space on the side opposite the supplied normal.
    pub fn plane(point: Vec3, normal: Vec3) -> Result<Self, GeometryError> {
        finite(&[point])?;
        let n = normal
            .try_normalize()
            .ok_or(Invalid("plane normal must be nonzero and finite"))?;
        Ok(Self::new(move |p| (p - point).dot(n)))
    }

    #[must_use]
    pub fn union(self, rhs: Self) -> Self {
        Self::new(move |p| self.distance(p).min(rhs.distance(p)))
    }
    #[must_use]
    pub fn intersection(self, rhs: Self) -> Self {
        Self::new(move |p| self.distance(p).max(rhs.distance(p)))
    }
    #[must_use]
    pub fn difference(self, rhs: Self) -> Self {
        Self::new(move |p| self.distance(p).max(-rhs.distance(p)))
    }

    /// Cubic smooth minimum with blend width k in model units.
    pub fn smooth_union(self, rhs: Self, k: f32) -> Result<Self, GeometryError> {
        positive(&[k])?;
        Ok(Self::new(move |p| {
            smooth_min(self.distance(p), rhs.distance(p), k)
        }))
    }
    pub fn smooth_intersection(self, rhs: Self, k: f32) -> Result<Self, GeometryError> {
        positive(&[k])?;
        Ok(Self::new(move |p| {
            -smooth_min(-self.distance(p), -rhs.distance(p), k)
        }))
    }
    pub fn smooth_difference(self, rhs: Self, k: f32) -> Result<Self, GeometryError> {
        positive(&[k])?;
        Ok(Self::new(move |p| {
            -smooth_min(-self.distance(p), rhs.distance(p), k)
        }))
    }

    /// A hollow wall extending `half_thickness` to either side of the surface.
    pub fn shell(self, half_thickness: f32) -> Result<Self, GeometryError> {
        positive(&[half_thickness])?;
        Ok(Self::new(move |p| self.distance(p).abs() - half_thickness))
    }

    /// Extract the zero surface. The grid must enclose the entire solid.
    /// Thin features need at least one interior grid sample to be visible.
    pub fn mesh(&self, grid: Grid) -> Result<Mesh, GeometryError> {
        let field = Samples::evaluate(self, grid)?;
        Surface::default().extract(&field)
    }
}

/// Distances on the corners of a regular grid, X varying fastest.
struct Samples {
    grid: Grid,
    stride: [usize; 3],
    /// Global lattice coordinate at the start of this dense block.
    origin: [usize; 3],
    step: Vec3,
    values: Vec<f32>,
}

impl Samples {
    fn evaluate(field: &Sdf, grid: Grid) -> Result<Self, GeometryError> {
        finite(&[grid.min, grid.max])?;
        let [nx, ny, nz] = grid.cells.map(|n| n as usize);
        if nx.min(ny).min(nz) < 2 || nx.saturating_mul(ny).saturating_mul(nz) > 1 << 22 {
            return Err(Invalid(
                "grid requires at least two cells per axis and at most 4,194,304 total",
            ));
        }
        let step = (grid.max - grid.min) / vec3(nx as f32, ny as f32, nz as f32);
        positive(&step.to_array())?;
        let stride = [1, nx + 1, (nx + 1) * (ny + 1)];
        let mut values = vec![0.; stride[2] * (nz + 1)];
        let mut samples = Self {
            grid,
            step,
            stride,
            origin: [0; 3],
            values: Vec::new(),
        };
        let sample = |(i, v): (usize, &mut f32)| {
            *v = field.distance(samples.position(i));
        };
        #[cfg(not(target_arch = "wasm32"))]
        values.par_iter_mut().enumerate().for_each(sample);
        #[cfg(target_arch = "wasm32")]
        values.iter_mut().enumerate().for_each(sample);
        for (i, &v) in values.iter().enumerate() {
            if !v.is_finite() {
                return Err(Invalid("nonfinite field sample"));
            }
            if v <= 0. {
                let [x, y, z] = samples.lattice(i);
                if x == 0 || y == 0 || z == 0 || x == nx || y == ny || z == nz {
                    return Err(Invalid("expand the grid to enclose the solid"));
                }
            }
        }
        samples.values = values;
        Ok(samples)
    }

    fn lattice(&self, i: usize) -> [usize; 3] {
        let [_, row, plane] = self.stride;
        [
            self.origin[0] + i % row,
            self.origin[1] + (i % plane) / row,
            self.origin[2] + i / plane,
        ]
    }

    fn global(&self, i: usize) -> usize {
        let [x, y, z] = self.lattice(i);
        let [nx, ny, _] = self.grid.cells.map(|n| n as usize + 1);
        x + nx * (y + ny * z)
    }

    fn offsets(&self) -> [usize; 8] {
        let [_, row, plane] = self.stride;
        [
            0,
            1,
            row,
            row + 1,
            plane,
            plane + 1,
            plane + row,
            plane + row + 1,
        ]
    }

    fn position(&self, i: usize) -> Vec3 {
        self.grid.min + self.step * Vec3::from_array(self.lattice(i).map(|v| v as f32))
    }

    fn gradient(&self, i: usize) -> Vec3 {
        let at = self.lattice(i);
        let d = std::array::from_fn(|j| {
            let lo = usize::from(at[j] > 0);
            let hi = usize::from(at[j] < self.grid.cells[j] as usize);
            (self.values[i + hi * self.stride[j]] - self.values[i - lo * self.stride[j]])
                / ((lo + hi) as f32 * self.step[j])
        });
        Vec3::from_array(d)
    }
}

#[derive(Default)]
struct Surface {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    faces: Vec<[u32; 3]>,
    edges: HashMap<(usize, usize), u32>,
}

impl Surface {
    fn extract(mut self, field: &Samples) -> Result<Mesh, GeometryError> {
        let [nx, ny, nz] = field.grid.cells.map(|n| n as usize);
        let [_, row, plane] = field.stride;
        let offsets = field.offsets();
        for z in 0..nz {
            // Only in-plane edges on the next slab can be reused.
            self.edges.retain(|&(a, _), _| a >= z * plane);
            for y in 0..ny {
                for x in 0..nx {
                    let origin = z * plane + y * row + x;
                    let corners = offsets.map(|k| origin + k);
                    let signs = corners.map(|i| field.values[i] < 0.);
                    if signs.iter().all(|&s| s == signs[0]) {
                        continue;
                    }
                    self.cell(field, corners)?;
                }
            }
        }
        self.finish()
    }

    fn cell(&mut self, field: &Samples, corners: [usize; 8]) -> Result<(), GeometryError> {
        // Six tetrahedra around the low-to-high body diagonal.
        for [a, b] in [[1, 3], [3, 2], [2, 6], [6, 4], [4, 5], [5, 1]] {
            self.tetrahedron(field, [corners[0], corners[a], corners[b], corners[7]])?;
        }
        Ok(())
    }

    fn finish(self) -> Result<Mesh, GeometryError> {
        Ok(Mesh::new(self.positions, self.faces)?.with_normals(self.normals)?)
    }

    fn crossing(&mut self, field: &Samples, i: usize, j: usize) -> u32 {
        let (a, b) = (i.min(j), i.max(j));
        *self
            .edges
            .entry((field.global(a), field.global(b)))
            .or_insert_with(|| {
                let (da, db) = (field.values[a], field.values[b]);
                // Keep exact lattice zeros from collapsing distinct edges.
                let t = (da / (da - db)).clamp(0.0001, 0.9999);
                let index = self.positions.len() as u32;
                let (p, q) = (field.position(a), field.position(b));
                self.positions.push(p.lerp(q, t));
                let n = field.gradient(a).lerp(field.gradient(b), t);
                self.normals.push(
                    n.try_normalize()
                        .unwrap_or_else(|| (q - p).normalize() * (db - da).signum()),
                );
                index
            })
    }

    fn tetrahedron(&mut self, field: &Samples, corners: [usize; 4]) -> Result<(), GeometryError> {
        // Partition corners into inside then outside. A two/two split
        // gives a quad, the remaining mixed cases give one triangle.
        let mut ids = [0; 4];
        let (mut count, mut last) = (0, 4);
        for v in corners {
            if field.values[v] < 0. {
                ids[count] = v;
                count += 1;
            } else {
                last -= 1;
                ids[last] = v;
            }
        }
        let [a, b, c, d] = ids;
        let mut edge = |i, j| self.crossing(field, i, j);
        let (first, second) = match count {
            1 => ([edge(a, b), edge(a, c), edge(a, d)], None),
            3 => ([edge(d, a), edge(d, b), edge(d, c)], None),
            2 => {
                let [i, j, k, l] = [edge(a, c), edge(a, d), edge(b, d), edge(b, c)];
                ([i, j, k], Some([i, k, l]))
            }
            _ => return Ok(()),
        };
        // The vector from an interior sample to an exterior one
        // points through the cut plane, even for a concave shape.
        let outward = field.position(d) - field.position(a);
        for mut tri in std::iter::once(first).chain(second) {
            if self.faces.len() >= field.grid.max_triangles as usize {
                return Err(Invalid("SDF triangle budget exceeded"));
            }
            let [p, q, r] = tri.map(|i| self.positions[i as usize]);
            let facing = (q - p).cross(r - p).dot(outward);
            if facing == 0. || !facing.is_finite() {
                return Err(Invalid("insufficient coordinate precision for the grid"));
            }
            if facing < 0. {
                tri.swap(1, 2);
            }
            self.faces.push(tri);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn closed(mesh: &Mesh) {
        let mut edges = HashMap::new();
        for &[a, b, c] in mesh.indices() {
            for pair in [(a, b), (b, c), (c, a)] {
                assert_ne!(pair.0, pair.1);
                assert!(edges.insert(pair, ()).is_none());
            }
        }
        for &(a, b) in edges.keys() {
            assert!(edges.contains_key(&(b, a)));
        }
    }

    #[test]
    fn sphere_has_shared_edges_and_outward_faces_on_lattice_zeros() {
        let shape = Sdf::sphere(Vec3::ZERO, 1.).unwrap();
        let grid = Grid::new(Vec3::splat(-1.5), Vec3::splat(1.5), [12, 18, 24]);
        let mesh = shape.mesh(grid).unwrap();
        closed(&mesh);
        for face in mesh.indices() {
            let [a, b, c] = face.map(|i| mesh.positions()[i as usize]);
            assert!(a.dot((b - a).cross(c - a)) > 0.);
        }
        for (&p, &n) in mesh.positions().iter().zip(mesh.normals().unwrap()) {
            assert!(shape.distance(p).abs() < 0.03);
            assert!(n.dot(p.normalize()) > 0.99);
        }
    }

    #[test]
    fn rounded_bore_is_open_and_repeatable() {
        let block = Sdf::rounded_box(Vec3::ZERO, Vec3::ONE, 0.15).unwrap();
        let bore = Sdf::cylinder(-Vec3::Y * 2., Vec3::Y * 2., 0.35).unwrap();
        let shape = block.smooth_difference(bore, 0.12).unwrap();
        assert!(shape.distance(Vec3::ZERO) > 0.);
        assert!(shape.distance(Vec3::X * 0.65) < 0.);
        let grid = Grid::new(Vec3::splat(-1.2), Vec3::splat(1.2), [24; 3]);
        let a = shape.mesh(grid).unwrap();
        let b = shape.mesh(grid).unwrap();
        closed(&a);
        assert_eq!(a.positions(), b.positions());
        assert_eq!(a.indices(), b.indices());
    }

    #[test]
    fn field_algebra_preserves_sign_and_blends() {
        let left = Sdf::sphere(-Vec3::X, 1.).unwrap();
        let right = Sdf::sphere(Vec3::X, 1.).unwrap();
        assert_eq!(left.clone().union(right.clone()).distance(Vec3::ZERO), 0.);
        assert_eq!(
            left.clone().intersection(right.clone()).distance(Vec3::X),
            1.
        );
        assert!(
            left.clone()
                .smooth_union(right.clone(), 0.3)
                .unwrap()
                .distance(Vec3::ZERO)
                < 0.
        );
        assert!(
            left.clone()
                .smooth_intersection(right.clone(), 0.3)
                .unwrap()
                .distance(Vec3::ZERO)
                > 0.
        );
        assert!(left.difference(right).distance(-Vec3::X) < 0.);
        let ring = Sdf::torus(Vec3::ZERO, Vec3::Y, 1., 0.15).unwrap();
        assert!(ring.distance(Vec3::X) < 0.);
        let shell = Sdf::capsule(Vec3::ZERO, Vec3::X, 0.5)
            .unwrap()
            .shell(0.1)
            .unwrap();
        assert!(shell.distance(Vec3::ZERO) > 0.);
        assert!(shell.distance(Vec3::Y * 0.5) < 0.);
    }

    #[test]
    fn rejects_invalid_or_truncated_grids_and_enforces_triangle_budget() {
        let shape = Sdf::sphere(Vec3::ZERO, 1.).unwrap();
        let mut grid = Grid::new(-Vec3::ONE, Vec3::ONE, [12; 3]);
        assert!(shape.mesh(grid).is_err());
        grid.max *= 2.;
        grid.min *= 2.;
        grid.max_triangles = 1;
        assert!(matches!(
            shape.mesh(grid),
            Err(Invalid("SDF triangle budget exceeded"))
        ));
        grid.cells = [u32::MAX; 3];
        assert!(shape.mesh(grid).is_err());
        assert!(Sdf::cylinder(Vec3::ZERO, Vec3::ZERO, 1.).is_err());
    }
}

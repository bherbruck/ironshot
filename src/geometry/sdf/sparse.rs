//! Hierarchical 8³-brick isosurface extraction, based on Bloodshot's sdf_grid.
//! All indexing uses the global lattice, including the one-sample normal halo.
use super::{GeometryError, Grid, Invalid, Mesh, Samples, Sdf, Surface, Vec3, finite, positive};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use std::collections::HashMap;

const SIDE: usize = 8;
const BATCH: usize = 64;
type Brick = [u16; 3];

/// Algorithms for [`Sdf::mesh_sparse`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SparseMesher {
    /// Same six tetrahedra per cell and surface crossings as [`Sdf::mesh`].
    #[default]
    Tetrahedra,
    /// One vertex per mixed-sign cell, at the mean of its edge crossings.
    /// Uses fewer triangles but can merge sheets occupying the same cell.
    SurfaceNets,
}

/// Pruning and memory limits. The output triangle budget is [`Grid::max_triangles`].
#[derive(Clone, Copy, Debug)]
pub struct SparseOptions {
    pub mesher: SparseMesher,
    /// Extract this field value instead of zero.
    pub iso: f32,
    /// Upper bound on distance change per unit of travel. One works for
    /// built-in primitives, CSG and strokes. For arbitrary functions supply
    /// a proven bound or zero to disable pruning. An underestimate can
    /// silently omit features.
    pub lipschitz: f32,
    /// Stop planning if more than this many 8³ bricks need processing.
    pub max_active_bricks: u32,
}

impl Default for SparseOptions {
    fn default() -> Self {
        Self {
            mesher: SparseMesher::default(),
            iso: 0.,
            lipschitz: 1.,
            max_active_bricks: 262_144,
        }
    }
}

/// Work and storage counts for one sparse extraction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SparseStats {
    pub total_bricks: usize,
    pub active_bricks: usize,
    pub visited_cells: usize,
    pub surface_cells: usize,
    /// Evaluations used to prune the hierarchy.
    pub planning_samples: u64,
    /// Evaluations in selected bricks, including overlapping halo samples.
    pub brick_samples: u64,
    /// Peak number of f32 distances held across the current brick batch.
    pub peak_sample_values: usize,
    /// Maximum live entries in the weld table. Excludes allocator capacity.
    pub peak_cache_entries: usize,
    pub vertices: usize,
    pub triangles: usize,
}

#[derive(Debug)]
pub struct SparseMesh {
    pub mesh: Mesh,
    pub stats: SparseStats,
}

/// A validated list of active bricks, ordered by Z, then Y, then X.
/// The borrowed field must return deterministic values throughout.
pub struct SparsePlan<'a> {
    field: &'a Sdf,
    grid: Grid,
    options: SparseOptions,
    step: Vec3,
    bricks: Vec<Brick>,
    total: usize,
    probes: u64,
}

impl Sdf {
    /// Plan sparse extraction for 2..=1024 cells per axis. The solid
    /// must be strictly contained in the domain. See [`SparseOptions::lipschitz`].
    pub fn plan_sparse(
        &self,
        grid: Grid,
        options: SparseOptions,
    ) -> Result<SparsePlan<'_>, GeometryError> {
        finite(&[grid.min, grid.max])?;
        if grid.cells.iter().any(|n| !(2..=1024).contains(n)) {
            return Err(Invalid("sparse grid requires 2..=1024 cells on each axis"));
        }
        if !options.iso.is_finite() || !options.lipschitz.is_finite() || options.lipschitz < 0. {
            return Err(Invalid(
                "iso must be finite and the Lipschitz bound finite and nonnegative",
            ));
        }
        let step = (grid.max - grid.min) / Vec3::from_array(grid.cells.map(|n| n as f32));
        positive(&step.to_array())?;
        if (grid.min + step).cmple(grid.min).any() || (grid.max - step).cmpge(grid.max).any() {
            return Err(Invalid("insufficient coordinate precision for the grid"));
        }
        let counts = grid.cells.map(|n| (n as usize).div_ceil(SIDE));
        let total = counts.iter().product();
        if options.lipschitz == 0. && total > options.max_active_bricks as usize {
            return Err(Invalid("active SDF brick budget exceeded"));
        }
        let mut plan = SparsePlan {
            field: self,
            grid,
            options,
            step,
            bricks: Vec::new(),
            total,
            probes: 0,
        };
        plan.visit([0; 3], counts)?;
        plan.bricks.sort_unstable_by_key(|&[x, y, z]| [z, y, x]);
        Ok(plan)
    }

    /// Extract a tiled isosurface without allocating the full distance grid.
    /// Cells smaller than the local sampling interval are not resolved.
    pub fn mesh_sparse(
        &self,
        grid: Grid,
        options: SparseOptions,
    ) -> Result<SparseMesh, GeometryError> {
        self.plan_sparse(grid, options)?.mesh()
    }
}

impl SparsePlan<'_> {
    pub fn total_bricks(&self) -> usize {
        self.total
    }
    pub fn active_bricks(&self) -> usize {
        self.bricks.len()
    }
    pub fn planning_samples(&self) -> u64 {
        self.probes
    }

    fn point(&self, coord: [usize; 3]) -> Vec3 {
        self.grid.min + self.step * Vec3::from_array(coord.map(|i| i as f32))
    }

    fn sample(&self, p: Vec3) -> Result<f32, GeometryError> {
        let d = self.field.distance(p) - self.options.iso;
        if !d.is_finite() {
            return Err(Invalid("nonfinite field sample"));
        }
        Ok(d)
    }

    // Discard a rectangular region only when a Lipschitz ball about its
    // center proves that the entire region lies on one side of the surface.
    fn rejects(&mut self, lo: Vec3, hi: Vec3, boundary: bool) -> Result<bool, GeometryError> {
        let center = lo + (hi - lo) * 0.5;
        let half = (hi - center).max(center - lo);
        let bound = half.length() * self.options.lipschitz;
        let scale = lo.abs().max(hi.abs()).max_element() * self.options.lipschitz;
        let slack = 8. * f32::EPSILON * (scale + self.options.iso.abs() + bound);
        self.probes += 1;
        let d = self.sample(center)?;
        if d.abs() <= bound + slack {
            return Ok(false);
        }
        if boundary && d < 0. {
            return Err(Invalid("expand the grid to enclose the solid"));
        }
        Ok(true)
    }

    fn visit(&mut self, lo: [usize; 3], hi: [usize; 3]) -> Result<(), GeometryError> {
        let end = self.grid.cells.map(|n| n as usize);
        let a = lo.map(|i| i * SIDE);
        let b = std::array::from_fn(|j| (hi[j] * SIDE).min(end[j]));
        let leaf = (0..3).all(|i| hi[i] - lo[i] == 1);
        if self.options.lipschitz > 0. {
            let boundary = (0..3).any(|i| a[i] == 0 || b[i] == end[i]);
            let (p, q) = (self.point(a), self.point(b));
            if self.rejects(p, q, boundary)? {
                return Ok(());
            }
            if leaf {
                // Refine the last decision with eight inexpensive probes
                // before scheduling up to 1331 lattice evaluations.
                let mid = p + (q - p) * 0.5;
                let mut keep = false;
                for mask in 0..8 {
                    let mut lower = p;
                    let mut upper = q;
                    let mut touches = false;
                    for i in 0..3 {
                        if (mask >> i) & 1 == 0 {
                            upper[i] = mid[i];
                            touches |= a[i] == 0;
                        } else {
                            lower[i] = mid[i];
                            touches |= b[i] == end[i];
                        }
                    }
                    if !self.rejects(lower, upper, touches)? {
                        keep = true;
                        break;
                    }
                }
                if !keep {
                    return Ok(());
                }
            }
        }
        if leaf {
            if self.bricks.len() >= self.options.max_active_bricks as usize {
                return Err(Invalid("active SDF brick budget exceeded"));
            }
            self.bricks.push(lo.map(|i| i as u16));
        } else {
            // Integer subdivision keeps odd dimensions and truncated edge
            // bricks exact. A one-brick axis contributes just one child.
            for mask in 0..8 {
                let (mut low, mut high) = (lo, hi);
                for i in 0..3 {
                    let mid = (lo[i] + hi[i]) / 2;
                    if (mask >> i) & 1 == 0 {
                        high[i] = mid;
                    } else {
                        low[i] = mid;
                    }
                }
                if (0..3).all(|i| low[i] < high[i]) {
                    self.visit(low, high)?;
                }
            }
        }
        Ok(())
    }

    fn tile(&self, brick: Brick) -> Result<Tile, GeometryError> {
        let limit = self.grid.cells.map(|n| n as usize);
        let lo = brick.map(|n| usize::from(n) * SIDE);
        let hi: [usize; 3] = std::array::from_fn(|i| (lo[i] + SIDE).min(limit[i]));
        // Halo samples let both sides of every brick interface compute
        // exactly the same centered differences as the dense mesher.
        let origin = lo.map(|i| i.saturating_sub(1));
        let last: [usize; 3] = std::array::from_fn(|i| (hi[i] + 1).min(limit[i]));
        let [nx, ny, nz] = std::array::from_fn(|i| last[i] - origin[i] + 1);
        let mut samples = Samples {
            grid: self.grid,
            step: self.step,
            origin,
            stride: [1, nx, nx * ny],
            values: Vec::with_capacity(nx * ny * nz),
        };
        for z in origin[2]..=last[2] {
            for y in origin[1]..=last[1] {
                for x in origin[0]..=last[0] {
                    let index = [x, y, z];
                    let d = self.sample(self.point(index))?;
                    if d <= 0. && (0..3).any(|i| index[i] == 0 || index[i] == limit[i]) {
                        return Err(Invalid("expand the grid to enclose the solid"));
                    }
                    samples.values.push(d);
                }
            }
        }
        let offsets = samples.offsets();
        let mut mixed = Vec::new();
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                let row = nx * ((y - origin[1]) + ny * (z - origin[2]));
                for x in lo[0]..hi[0] {
                    let base = row + (x - origin[0]);
                    let sign = samples.values[base] < 0.;
                    if offsets[1..]
                        .iter()
                        .any(|&d| (samples.values[base + d] < 0.) != sign)
                    {
                        mixed.push(base as u16);
                    }
                }
            }
        }
        let count = (0..3).map(|i| hi[i] - lo[i]).product();
        Ok(Tile {
            samples,
            mixed,
            count,
        })
    }

    /// Sample in bounded batches. Native builds evaluate independent bricks
    /// with Rayon. Ordered emission gives identical results across thread counts.
    pub fn mesh(&self) -> Result<SparseMesh, GeometryError> {
        let mut stats = SparseStats {
            total_bricks: self.total,
            active_bricks: self.bricks.len(),
            planning_samples: self.probes,
            ..Default::default()
        };
        let mut surface = Surface::default();
        let [nx, ny, _] = self.grid.cells.map(|n| n as usize + 1);
        let plane = nx * ny;
        let mut slab = None;
        let mut cells = HashMap::new();
        for batch in self.bricks.chunks(BATCH) {
            #[cfg(not(target_arch = "wasm32"))]
            let tiles: Vec<_> = batch.par_iter().map(|&b| self.tile(b)).collect();
            #[cfg(target_arch = "wasm32")]
            let tiles: Vec<_> = batch.iter().map(|&b| self.tile(b)).collect();
            let mut batch_samples = 0;
            for (&brick, tile) in batch.iter().zip(tiles) {
                let tile = tile?;
                let samples = &tile.samples;
                batch_samples += samples.values.len();
                stats.brick_samples += samples.values.len() as u64;
                stats.visited_cells += tile.count;
                stats.surface_cells += tile.mixed.len();
                let z = usize::from(brick[2]) * SIDE;
                if slab != Some(z) {
                    // Only the immediately preceding plane can contribute
                    // cell vertices or edge crossings to the next slab.
                    surface.edges.retain(|&(a, _), _| a >= z * plane);
                    cells.retain(|&a, _| a >= z.saturating_sub(1) * plane);
                    slab = Some(z);
                }
                let offsets = samples.offsets();
                for base in tile.mixed {
                    let corners = offsets.map(|i| i + usize::from(base));
                    match self.options.mesher {
                        SparseMesher::Tetrahedra => surface.cell(samples, corners)?,
                        SparseMesher::SurfaceNets => {
                            surface.net_cell(samples, corners, &mut cells)?
                        }
                    }
                }
                stats.peak_cache_entries = stats
                    .peak_cache_entries
                    .max(surface.edges.len() + cells.len());
            }
            stats.peak_sample_values = stats.peak_sample_values.max(batch_samples);
        }
        stats.vertices = surface.positions.len();
        stats.triangles = surface.faces.len();
        Ok(SparseMesh {
            mesh: surface.finish()?,
            stats,
        })
    }
}

struct Tile {
    samples: Samples,
    mixed: Vec<u16>,
    count: usize,
}

impl Surface {
    fn net_cell(
        &mut self,
        field: &Samples,
        corners: [usize; 8],
        cells: &mut HashMap<usize, u32>,
    ) -> Result<(), GeometryError> {
        let mut sum = Vec3::ZERO;
        let mut gradient = Vec3::ZERO;
        let mut fallback = Vec3::ZERO;
        let mut count = 0;
        let mut emit = [false; 3];
        for (axis, edge) in emit.iter_mut().enumerate() {
            let bit = 1 << axis;
            for i in 0..8 {
                if i & bit != 0 {
                    continue;
                }
                let (a, b) = (corners[i], corners[i + bit]);
                let (da, db) = (field.values[a], field.values[b]);
                if (da < 0.) == (db < 0.) {
                    continue;
                }
                if i == 0 {
                    *edge = true;
                }
                let t = (da / (da - db)).clamp(0.0001, 0.9999);
                sum += field.position(a).lerp(field.position(b), t);
                gradient += field.gradient(a).lerp(field.gradient(b), t);
                fallback = Vec3::AXES[axis] * (db - da).signum();
                count += 1;
            }
        }
        let index = self.positions.len() as u32;
        let id = field.global(corners[0]);
        cells.insert(id, index);
        self.positions.push(sum / count as f32);
        self.normals
            .push(gradient.try_normalize().unwrap_or(fallback));

        // For each crossing, the last of its four incident cells owns the
        // quad. Its three lower-index neighbors have already been emitted.
        let [nx, ny, _] = field.grid.cells.map(|n| n as usize + 1);
        let strides = [1, nx, nx * ny];
        let inside = field.values[corners[0]] < 0.;
        for (axis, active) in emit.into_iter().enumerate() {
            if !active {
                continue;
            }
            if self.faces.len() + 2 > field.grid.max_triangles as usize {
                return Err(Invalid("SDF triangle budget exceeded"));
            }
            let u = strides[(axis + 1) % 3];
            let v = strides[(axis + 2) % 3];
            let neighbor = |offset: usize| {
                id.checked_sub(offset)
                    .and_then(|key| cells.get(&key))
                    .copied()
                    .ok_or(Invalid(
                        "missing neighboring surface cell, check the Lipschitz bound",
                    ))
            };
            let (a, b, c, d) = (index, neighbor(u)?, neighbor(u + v)?, neighbor(v)?);
            let [p, q, r, s] = [a, b, c, d].map(|k| self.positions[k as usize]);
            let mut triangles = if p.distance_squared(r) <= q.distance_squared(s) {
                [[a, b, c], [a, c, d]]
            } else {
                [[a, b, d], [b, c, d]]
            };
            if !inside {
                for face in &mut triangles {
                    face.swap(1, 2);
                }
            }
            self.faces.extend(triangles);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::sdf::{Brush, BrushMode, Sculpt};
    use glam::vec3;
    use std::collections::HashSet;

    /// Compare oriented triangles, including normals, independent of brick order.
    fn geometry(mesh: &Mesh) -> Vec<[[u32; 6]; 3]> {
        let mut faces: Vec<_> = mesh
            .indices()
            .iter()
            .map(|tri| {
                tri.map(|k| {
                    let p = mesh.positions()[k as usize];
                    let n = mesh.normals().unwrap()[k as usize];
                    [p.x, p.y, p.z, n.x, n.y, n.z].map(f32::to_bits)
                })
            })
            .collect();
        faces.sort_unstable();
        faces
    }

    fn closed(mesh: &Mesh) {
        let mut edges = HashSet::new();
        for &[a, b, c] in mesh.indices() {
            for edge in [(a, b), (b, c), (c, a)] {
                assert!(edges.insert(edge));
            }
        }
        for &(a, b) in &edges {
            assert!(edges.contains(&(b, a)), "open edge {a} -> {b}");
        }
    }

    #[test]
    fn uneven_bricks_match_dense_triangles_and_halo_normals_exactly() {
        let block = Sdf::rounded_box(Vec3::ZERO, vec3(0.9, 0.4, 0.51), 0.15).unwrap();
        let bore = Sdf::cylinder(-Vec3::Y, Vec3::Y, 0.19).unwrap();
        let shape = block.smooth_difference(bore, 0.09).unwrap();
        let mut model = Sculpt::new(shape);
        model
            .stroke(
                Brush {
                    mode: BrushMode::Add,
                    radius: 0.14,
                    blend: 0.09,
                },
                &[vec3(0.5, -0.3, 0.48), vec3(0.2, 0.3, 0.5)],
            )
            .unwrap();
        let field = model.snapshot();
        let grid = Grid::new(vec3(-1.5, -1.1, -1.4), vec3(1.3, 1.3, 1.4), [51, 43, 49]);
        let dense = field.mesh(grid).unwrap();
        let sparse = field.mesh_sparse(grid, SparseOptions::default()).unwrap();
        closed(&sparse.mesh);
        assert!(sparse.stats.active_bricks < sparse.stats.total_bricks);
        assert_eq!(dense.positions().len(), sparse.stats.vertices);
        assert_eq!(dense.indices().len(), sparse.stats.triangles);
        assert!(geometry(&dense) == geometry(&sparse.mesh));
    }

    #[test]
    fn nets_weld_across_bricks_and_keep_outward_orientation() {
        let sphere = Sdf::sphere(Vec3::ZERO, 0.58).unwrap();
        let grid = Grid::new(-Vec3::ONE, Vec3::ONE, [61, 60, 57]);
        let opts = SparseOptions {
            mesher: SparseMesher::SurfaceNets,
            iso: 0.03,
            ..Default::default()
        };
        let a = sphere.mesh_sparse(grid, opts).unwrap();
        let b = sphere
            .mesh_sparse(
                grid,
                SparseOptions {
                    lipschitz: 0.,
                    ..opts
                },
            )
            .unwrap();
        assert_eq!(b.stats.active_bricks, b.stats.total_bricks);
        assert_eq!(a.mesh.positions(), b.mesh.positions());
        assert_eq!(a.mesh.indices(), b.mesh.indices());
        assert_eq!(a.mesh.normals(), b.mesh.normals());
        assert_eq!(a.stats.vertices, a.stats.surface_cells);
        assert_eq!(a.stats.triangles, 2 * a.stats.vertices - 4);
        closed(&a.mesh);
        for (&p, &n) in a.mesh.positions().iter().zip(a.mesh.normals().unwrap()) {
            assert!((p.length() - 0.61).abs() < 0.002);
            assert!(p.normalize().dot(n) > 0.999);
        }
        for tri in a.mesh.indices() {
            let [a, b, c] = tri.map(|k| a.mesh.positions()[k as usize]);
            assert!(a.dot((b - a).cross(c - a)) > 0.);
        }
    }

    #[test]
    fn tiny_part_in_a_billion_cell_domain_uses_bounded_work() {
        let shape = Sdf::sphere(vec3(-0.41, 0.13, 0.22), 0.033).unwrap();
        let grid = Grid::new(-Vec3::ONE, Vec3::ONE, [1024; 3]);
        assert!(shape.mesh(grid).is_err());
        let result = shape.mesh_sparse(grid, SparseOptions::default()).unwrap();
        let stats = result.stats;
        assert_eq!(stats.total_bricks, 128usize.pow(3));
        assert!(stats.active_bricks < 512);
        assert!(stats.brick_samples + stats.planning_samples < 1_000_000);
        assert!(stats.peak_sample_values <= 64 * 11 * 11 * 11);
        assert!(stats.peak_cache_entries < stats.vertices);
        closed(&result.mesh);
    }

    #[test]
    fn sparse_limits_boundary_and_nonfinite_samples() {
        let field = Sdf::sphere(Vec3::ZERO, 0.5).unwrap();
        let mut grid = Grid::new(-Vec3::ONE, Vec3::ONE, [32; 3]);
        let options = SparseOptions::default();
        assert!(
            field
                .plan_sparse(
                    grid,
                    SparseOptions {
                        max_active_bricks: 0,
                        ..options
                    }
                )
                .is_err()
        );
        assert!(
            field
                .plan_sparse(
                    grid,
                    SparseOptions {
                        lipschitz: -1.,
                        ..options
                    }
                )
                .is_err()
        );
        assert!(Sdf::new(|_| f32::NAN).mesh_sparse(grid, options).is_err());
        assert!(
            Sdf::sphere(Vec3::ZERO, 3.)
                .unwrap()
                .mesh_sparse(grid, options)
                .is_err()
        );
        assert!(
            Sdf::sphere(Vec3::X * 0.5, 0.5)
                .unwrap()
                .mesh_sparse(grid, options)
                .is_err()
        );
        grid.max_triangles = 1;
        for mesher in [SparseMesher::Tetrahedra, SparseMesher::SurfaceNets] {
            assert!(matches!(
                field.mesh_sparse(grid, SparseOptions { mesher, ..options }),
                Err(Invalid("SDF triangle budget exceeded"))
            ));
        }
        grid.cells = [1025, 2, 2];
        assert!(field.plan_sparse(grid, options).is_err());
    }

    #[test]
    fn swept_strokes_freeze_branch_and_undo() {
        let base = Sdf::sphere(Vec3::ZERO, 0.5).unwrap();
        let mut sculpt = Sculpt::new(base);
        let hill = Brush {
            mode: BrushMode::Add,
            radius: 0.15,
            blend: 0.04,
        };
        let cutter = Brush {
            mode: BrushMode::Carve,
            radius: 0.13,
            blend: 0.,
        };
        let p = Vec3::X * 0.56;
        sculpt.stroke(hill, &[p, p]).unwrap();
        let frozen = sculpt.snapshot();
        assert_eq!(frozen.distance(p), -hill.radius);
        sculpt.stroke(cutter, &[p - Vec3::Y, p + Vec3::Y]).unwrap();
        assert_eq!(sculpt.snapshot().distance(p), cutter.radius);
        assert_eq!(frozen.distance(p), -hill.radius);
        assert!(sculpt.undo());
        assert!(sculpt.stroke(hill, &[Vec3::NAN]).is_err());
        assert!(sculpt.redo());
        assert!(sculpt.undo());
        sculpt.stroke(cutter, &[Vec3::ZERO]).unwrap();
        assert!(!sculpt.redo());
        assert_eq!(sculpt.stroke_count(), 2);
        assert!(sculpt.snapshot().distance(Vec3::ZERO) > 0.);
        assert!(sculpt.snapshot().distance(p) < 0.);
    }
}

//! Deterministic atlas generation for indexed meshes and CAD triangle soups.
mod bake;
mod charts;
mod pack;

use super::{GeometryError, Invalid, Mesh, Vec2, Vec3, check_grid, validate::check_intersections};
use glam::{DVec2, DVec3};
use std::collections::HashMap;

/// Atlas dimensions are texels. UV coordinates have their origin at the top left.
#[derive(Clone, Copy, Debug)]
pub struct UnwrapOptions {
    pub width: u32,
    pub height: u32,
    /// Reserved on every side of each island, including at the atlas border.
    pub padding: u32,
    /// Separate incident faces at this dihedral angle, in degrees.
    pub crease_degrees: f32,
    /// Upper bound on the ratio of maximum to minimum local linear scale
    /// in texel space, with a small allowance for f32 UV quantization.
    pub max_stretch: f32,
    /// Keep different authored CAD labels on separate charts.
    pub respect_face_labels: bool,
    /// Cut edges where source texture coordinates differ across the edge.
    pub respect_uv_seams: bool,
}

impl Default for UnwrapOptions {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 1024,
            padding: 4,
            crease_degrees: 45.,
            max_stretch: 1.35,
            respect_face_labels: true,
            respect_uv_seams: true,
        }
    }
}

impl UnwrapOptions {
    fn validate(self) -> Result<(), GeometryError> {
        if !(1..=8192).contains(&self.width)
            || !(1..=8192).contains(&self.height)
            || self.padding.saturating_mul(2) >= self.width.min(self.height)
            || !(0.0..=180.).contains(&self.crease_degrees)
            || !self.max_stretch.is_finite()
            || self.max_stretch < 1.
        {
            return Err(Invalid(
                "invalid UV atlas dimensions, padding, crease or stretch limit",
            ));
        }
        Ok(())
    }
    fn size(self) -> DVec2 {
        DVec2::new(self.width as f64, self.height as f64)
    }
}

/// Strategy used to flatten an island.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UvMethod {
    /// Orthogonal projection, normalized to preserve total surface area.
    Projection,
    /// Unfolded along triangle edges using intrinsic edge lengths.
    Unfolded,
}

#[derive(Clone, Copy, Debug)]
pub struct UvIsland {
    pub method: UvMethod,
    /// Bounds of the mapped triangles in normalized UVs, excluding padding.
    pub min: Vec2,
    pub max: Vec2,
    pub triangles: usize,
    pub max_stretch: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct UvStats {
    /// Fraction of texture area covered by triangles, excluding gutters.
    pub coverage: f64,
    /// Nominal linear texture density, in texels per mesh unit.
    pub texels_per_unit: f64,
    /// Range of square roots of per-face texel area divided by surface area.
    pub density_range: [f64; 2],
    /// Largest ratio of principal stretches over the stored f32 mapping.
    pub max_stretch: f64,
}

/// A packed single-tile atlas and its correspondence to the source mesh.
#[derive(Clone, Debug)]
pub struct UvAtlas {
    /// Original triangle order and winding with vertices split at seams.
    pub mesh: Mesh,
    pub islands: Vec<UvIsland>,
    /// For each triangle, an index into [`Self::islands`].
    pub triangle_islands: Vec<u32>,
    /// For each output vertex, its index in the input mesh.
    pub source_vertices: Vec<u32>,
    pub stats: UvStats,
    options: UnwrapOptions,
}

impl UvAtlas {
    pub fn options(&self) -> UnwrapOptions {
        self.options
    }

    /// Reuse the same UV layout on another animation frame. The input
    /// must have the original triangle order and vertex indices. Positions,
    /// normals and CAD labels come from the new mesh. Stretch statistics
    /// continue to describe the frame on which the atlas was generated.
    pub fn apply_to(&self, source: &Mesh) -> Result<Mesh, GeometryError> {
        let indices = self.mesh.indices();
        let uvs = self.mesh.uvs().ok_or(Invalid("missing atlas UVs"))?;
        if self.source_vertices.len() != uvs.len()
            || self
                .source_vertices
                .iter()
                .any(|&i| i as usize >= source.positions().len())
            || indices.len() != source.indices().len()
            || indices
                .iter()
                .zip(source.indices())
                .any(|(new, old)| new.map(|i| self.source_vertices[i as usize]) != *old)
        {
            return Err(Invalid("atlas requires the original mesh topology"));
        }
        transfer(
            source,
            &self.source_vertices,
            indices.to_vec(),
            uvs.to_vec(),
        )
    }
}

struct Chart {
    faces: Vec<usize>,
    coords: Vec<[DVec2; 3]>,
    method: UvMethod,
    size: DVec2,
}

/// Generate non-overlapping UV islands for a procedural or imported mesh.
/// Exactly coincident edge endpoints establish adjacency, including across
/// duplicated vertices. Hard normals, open edges, inconsistent winding and
/// non-manifold edges create seams. The original UVs are replaced. Original
/// normals and CAD labels are retained. Tangents are omitted so normal maps
/// can derive a basis from the new UVs.
///
/// ```
/// use ironshot::{geometry::{cuboid, unwrap_uv, UnwrapOptions}, glam::Vec3};
/// let block = cuboid(Vec3::ONE)?;
/// let atlas = unwrap_uv(&block, UnwrapOptions::default())?;
/// assert_eq!(atlas.islands.len(), 6);
/// assert_eq!(atlas.mesh.positions().len(), 24);
/// # Ok::<(), ironshot::geometry::GeometryError>(())
/// ```
pub fn unwrap_uv(mesh: &Mesh, options: UnwrapOptions) -> Result<UvAtlas, GeometryError> {
    options.validate()?;
    check_grid(mesh.positions().len(), 1)?;
    check_grid(mesh.indices().len(), 3)?;
    let charts = charts::build(mesh, options)?;
    let (scale, placements) = pack::place(&charts, options)?;
    let mut indices = vec![[0; 3]; mesh.indices().len()];
    let mut triangle_islands = vec![0; indices.len()];
    let mut source_vertices = Vec::new();
    let mut keys = HashMap::new();
    let mut uvs = Vec::new();
    let mut islands = Vec::with_capacity(charts.len());
    let mut stats = UvStats {
        coverage: 0.,
        texels_per_unit: scale,
        density_range: [f64::INFINITY, 0.],
        max_stretch: 1.,
    };
    let size = options.size();
    for (id, (chart, placement)) in charts.into_iter().zip(placements).enumerate() {
        let mut island = UvIsland {
            method: chart.method,
            min: Vec2::ONE,
            max: Vec2::ZERO,
            triangles: chart.faces.len(),
            max_stretch: 1.,
        };
        for (face, coords) in chart.faces.into_iter().zip(chart.coords) {
            triangle_islands[face] = id as u32;
            let uv = coords.map(|q| (placement.map(q * scale) / size).as_vec2());
            let original = mesh.indices()[face];
            let p = original.map(|i| mesh.positions()[i as usize].as_dvec3());
            let texels = uv.map(|q| q.as_dvec2() * size);
            let (area, density, stretch) = distortion(p, texels)?;
            stats.coverage += area / (size.x * size.y);
            stats.density_range[0] = stats.density_range[0].min(density);
            stats.density_range[1] = stats.density_range[1].max(density);
            stats.max_stretch = stats.max_stretch.max(stretch);
            island.max_stretch = island.max_stretch.max(stretch);
            if stretch > f64::from(options.max_stretch) * 1.0001 {
                return Err(Invalid("packed UV stretch exceeds the requested limit"));
            }
            for ((slot, old), coord) in indices[face].iter_mut().zip(original).zip(uv) {
                island.min = island.min.min(coord);
                island.max = island.max.max(coord);
                *slot = *keys
                    .entry((old, coord.to_array().map(f32::to_bits)))
                    .or_insert_with(|| {
                        source_vertices.push(old);
                        uvs.push(coord);
                        (uvs.len() - 1) as u32
                    });
            }
        }
        islands.push(island);
    }
    // Check the final quantized UVs, including adjacency across seams.
    let flat = Mesh::new(uvs.iter().map(|p| p.extend(0.)).collect(), indices.clone())?;
    check_intersections(&flat)
        .map_err(|_| Invalid("UV islands intersect after coordinate quantization"))?;
    let result = transfer(mesh, &source_vertices, indices, uvs)?;
    Ok(UvAtlas {
        mesh: result,
        islands,
        triangle_islands,
        source_vertices,
        stats,
        options,
    })
}

fn transfer(
    mesh: &Mesh,
    source_vertices: &[u32],
    indices: Vec<[u32; 3]>,
    uvs: Vec<Vec2>,
) -> Result<Mesh, GeometryError> {
    let mut result = Mesh::new(
        source_vertices
            .iter()
            .map(|&i| mesh.positions()[i as usize])
            .collect(),
        indices,
    )?
    .with_uvs(uvs)?;
    if let Some(normals) = mesh.normals() {
        result = result.with_normals(
            source_vertices
                .iter()
                .map(|&i| normals[i as usize])
                .collect(),
        )?;
    }
    if let Some(labels) = mesh.face_labels() {
        result = result.with_faces(labels.to_vec())?;
    }
    Ok(result)
}

// Express the UV Jacobian in an orthonormal basis of the 3D triangle.
// The larger eigenvalue of JᵀJ divided by |det J| equals σ_max / σ_min.
fn distortion(
    [a, b, c]: [DVec3; 3],
    [p, q, r]: [DVec2; 3],
) -> Result<(f64, f64, f64), GeometryError> {
    let (e, f) = (b - a, c - a);
    let length = e.length();
    let x = (q - p) / length;
    let y = ((r - p) - x * (e.dot(f) / length)) * (length / e.cross(f).length());
    let det = x.perp_dot(y);
    let (u, v) = (x.length_squared(), y.length_squared());
    let ratio = 0.5 * (u + v + (u - v).hypot(2. * x.dot(y))) / det;
    if det <= 0. || !ratio.is_finite() {
        return Err(Invalid("collapsed or inverted UV triangle"));
    }
    Ok((0.5 * (q - p).perp_dot(r - p), det.sqrt(), ratio))
}

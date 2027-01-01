//! Local isotropic remeshing of CAD solids and trimmed sheets.
mod operations;
mod reference;
mod sheet;

pub use sheet::{remesh_sheet, remesh_sheet_adaptive, validate_sheet};

use super::{GeometryError, Invalid, Mesh, Vec2, Vec3, check_grid, validate_solid};
use glam::DVec3;
use reference::Reference;
use std::collections::{HashMap, HashSet};

/// Quality and resource controls shared by solid and sheet remeshing.
#[derive(Debug, Clone, Copy)]
pub struct RemeshOptions {
    /// Number of split, collapse, flip and relaxation sweeps, from 1 to 32.
    pub iterations: u32,
    /// Pin edges whose dihedral angle reaches this threshold in degrees.
    /// At 180 degrees only explicit seams and CAD boundaries are pinned.
    pub crease_degrees: f32,
    /// Permit midpoint insertion on open sheet boundaries. Set to false
    /// when a neighboring part needs the original trim segmentation.
    /// Existing trim vertices stay fixed in both modes.
    pub split_boundary_edges: bool,
    /// Hard limit, including temporary triangles during a refinement sweep.
    pub max_triangles: usize,
    /// Reject results exceeding this sampled, bidirectional surface distance.
    /// Sampling covers vertices, edge midpoints and centroids in each patch.
    /// A continuous Hausdorff bound requires a separate analysis.
    pub max_deviation: Option<f32>,
}

impl Default for RemeshOptions {
    fn default() -> Self {
        Self {
            iterations: 5,
            crease_degrees: 45.,
            split_boundary_edges: true,
            max_triangles: 1_000_000,
            max_deviation: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RemeshStats {
    /// Number of edges bisected, including those along pinned features.
    pub splits: usize,
    /// Number of interior edges contracted.
    pub collapses: usize,
    /// Number of two-triangle neighborhoods with a replaced diagonal.
    pub flips: usize,
    /// Accepted vertex moves across all sweeps, including repeated moves.
    pub relaxed_vertices: usize,
    /// Largest observed distance, sampled in both directions.
    pub sampled_deviation: f64,
}

#[derive(Debug, Clone)]
pub struct Remeshed {
    pub mesh: Mesh,
    pub stats: RemeshStats,
}

/// Remesh a closed surface towards a uniform edge length in mesh units.
/// See [`remesh_adaptive`] for feature handling and termination criteria.
///
/// ```
/// use ironshot::{geometry::{cuboid, remesh, RemeshOptions}, glam::Vec3};
/// let block = cuboid(Vec3::ONE)?;
/// let result = remesh(&block, 0.25, RemeshOptions::default())?;
/// assert!(result.stats.splits > 0);
/// assert!(result.stats.sampled_deviation < 1e-6);
/// # Ok::<(), ironshot::geometry::GeometryError>(())
/// ```
pub fn remesh(
    mesh: &Mesh,
    target_edge: f32,
    options: RemeshOptions,
) -> Result<Remeshed, GeometryError> {
    remesh_adaptive(mesh, options, |_| target_edge)
}

/// Rebuild a closed surface using a positive local edge length function in
/// model coordinates. Shorter lengths request finer detail. Edges above 4/3
/// of the target are split. Interior edges below 4/5 are collapse candidates.
/// Iterations and locked features can leave edges outside this target range.
///
/// Sharp edges, UV/normal seams and explicit CAD face boundaries may be
/// subdivided but never moved or removed. Free vertices are projected onto
/// their original surface patch. Normals and UVs are interpolated when
/// present. Tangents are dropped so shading can derive them from the new UVs.
/// Both meshes must pass [`validate_solid`].
pub fn remesh_adaptive(
    mesh: &Mesh,
    options: RemeshOptions,
    target: impl Fn(Vec3) -> f32,
) -> Result<Remeshed, GeometryError> {
    rebuild(mesh, options, target, Domain::Solid)
}

enum Domain {
    Solid,
    Sheet,
}

fn rebuild(
    mesh: &Mesh,
    options: RemeshOptions,
    target: impl Fn(Vec3) -> f32,
    domain: Domain,
) -> Result<Remeshed, GeometryError> {
    if !(1..=32).contains(&options.iterations)
        || !(0.0..=180.).contains(&options.crease_degrees)
        || options
            .max_deviation
            .is_some_and(|d| !d.is_finite() || d < 0.)
        || options.max_triangles < mesh.indices().len()
    {
        return Err(Invalid(
            "invalid remesh settings or insufficient triangle budget",
        ));
    }
    check_grid(mesh.positions().len(), 1)?;
    if matches!(domain, Domain::Solid) {
        // Release the solid validator's working buffers before constructing
        // the editable surface and its adjacency.
        validate_solid(mesh)?;
    }
    let mut source = Surface::welded(mesh);
    let topology = Topology::new(&source)?;
    let signature = match domain {
        Domain::Solid => None,
        Domain::Sheet => Some(sheet::inspect(mesh, &source, &topology)?),
    };
    source.partition(options.crease_degrees, topology);
    let reference = Reference::new(&source);
    let mut work = source.clone();
    let mut stats = RemeshStats::default();
    for _ in 0..options.iterations {
        stats.splits += work.split(&target, options, &reference)?;
        stats.collapses += work.collapse(&target, &reference)?;
        stats.flips += work.flip()?;
        stats.relaxed_vertices += work.relax(&reference)?;
    }
    let output = work.write(mesh)?;
    if let Some(expected) = signature {
        if sheet::signature(&output)? != expected {
            return Err(Invalid("remeshing changed sheet topology"));
        }
    } else {
        validate_solid(&output)?;
    }
    let inverse = Reference::new(&work);
    stats.sampled_deviation = reference.deviation(&work)?.max(inverse.deviation(&source)?);
    if options
        .max_deviation
        .is_some_and(|d| stats.sampled_deviation > f64::from(d))
    {
        return Err(Invalid("remesh exceeds sampled deviation tolerance"));
    }
    Ok(Remeshed {
        mesh: output,
        stats,
    })
}

type Edge = [usize; 2];

fn edge(a: usize, b: usize) -> Edge {
    [a.min(b), a.max(b)]
}

#[derive(Clone, Copy, PartialEq)]
struct Attributes {
    normal: Vec3,
    uv: Vec2,
}

impl Attributes {
    fn blend([a, b, c]: [Self; 3], w: DVec3) -> Self {
        let normal =
            a.normal.as_dvec3() * w.x + b.normal.as_dvec3() * w.y + c.normal.as_dvec3() * w.z;
        let uv = a.uv.as_dvec2() * w.x + b.uv.as_dvec2() * w.y + c.uv.as_dvec2() * w.z;
        Self {
            normal: normal.normalize_or_zero().as_vec3(),
            uv: uv.as_vec2(),
        }
    }
}

#[derive(Clone, Copy)]
struct Corner {
    id: usize,
    attr: Attributes,
}

#[derive(Clone, Copy)]
struct Face {
    corners: [Corner; 3],
    patch: usize,
    label: u32,
}

impl Face {
    fn ids(self) -> [usize; 3] {
        self.corners.map(|c| c.id)
    }

    fn from(self, id: usize) -> [Corner; 3] {
        let mut c = self.corners;
        c.rotate_left(self.ids().iter().position(|&v| v == id).unwrap());
        c
    }

    fn points(self, surface: &Surface) -> [DVec3; 3] {
        self.corners.map(|c| surface.points[c.id])
    }
}

fn normal([a, b, c]: [DVec3; 3]) -> DVec3 {
    (b - a).cross(c - a)
}

#[derive(Clone)]
struct Surface {
    points: Vec<DVec3>,
    faces: Vec<Face>,
    features: HashSet<Edge>,
    patches: usize,
}

impl Surface {
    fn welded(mesh: &Mesh) -> Self {
        let mut points = Vec::new();
        let mut ids = HashMap::new();
        let mut faces = Vec::with_capacity(mesh.indices().len());
        for (i, indices) in mesh.indices().iter().enumerate() {
            let corners = indices.map(|idx| {
                let j = idx as usize;
                let p = mesh.positions()[j];
                let key = p.to_array().map(|x| if x == 0. { 0 } else { x.to_bits() });
                let id = *ids.entry(key).or_insert_with(|| {
                    points.push(p.as_dvec3());
                    points.len() - 1
                });
                let attr = Attributes {
                    normal: mesh.normals().map_or(Vec3::ZERO, |n| n[j]),
                    uv: mesh.uvs().map_or(Vec2::ZERO, |uv| uv[j]),
                };
                Corner { id, attr }
            });
            let label = mesh.face_labels().map_or(0, |labels| labels[i]);
            faces.push(Face {
                corners,
                patch: usize::MAX,
                label,
            });
        }
        Self {
            points,
            faces,
            features: HashSet::new(),
            patches: 0,
        }
    }

    fn partition(&mut self, degrees: f32, topology: Topology) {
        let threshold = f64::from(degrees).to_radians().cos();
        let mut adjacent = vec![Vec::new(); self.faces.len()];
        self.features
            .extend(topology.boundary.iter().map(|&([a, b], _)| edge(a, b)));
        for ([a, b], [i, j]) in topology.edges {
            let (f, g) = (self.faces[i], self.faces[j]);
            let [u, v, _] = f.from(a);
            let [y, x, _] = g.from(b);
            let n = normal(f.points(self)).normalize();
            let m = normal(g.points(self)).normalize();
            if f.label != g.label
                || u.attr != x.attr
                || v.attr != y.attr
                || (degrees < 180. && n.dot(m) <= threshold)
            {
                self.features.insert([a, b]);
            } else {
                adjacent[i].push(j);
                adjacent[j].push(i);
            }
        }
        for start in 0..self.faces.len() {
            if self.faces[start].patch != usize::MAX {
                continue;
            }
            let mut stack = vec![start];
            self.faces[start].patch = self.patches;
            while let Some(i) = stack.pop() {
                for &j in &adjacent[i] {
                    if self.faces[j].patch == usize::MAX {
                        self.faces[j].patch = self.patches;
                        stack.push(j);
                    }
                }
            }
            self.patches += 1;
        }
    }

    fn write(&self, source: &Mesh) -> Result<Mesh, GeometryError> {
        let mut keys = HashMap::new();
        let mut points = Vec::new();
        let mut uv = Vec::new();
        let mut normals = Vec::new();
        let mut triangles = Vec::with_capacity(self.faces.len());
        for f in &self.faces {
            triangles.push(f.corners.map(|c| {
                let key = (
                    c.id,
                    c.attr.uv.to_array().map(f32::to_bits),
                    c.attr.normal.to_array().map(f32::to_bits),
                );
                *keys.entry(key).or_insert_with(|| {
                    points.push(self.points[c.id].as_vec3());
                    if source.normals().is_some() {
                        normals.push(c.attr.normal);
                    }
                    if source.uvs().is_some() {
                        uv.push(c.attr.uv);
                    }
                    (points.len() - 1) as u32
                })
            }));
        }
        check_grid(points.len(), 1)?;
        let mut mesh = Mesh::new(points, triangles)?;
        if source.face_labels().is_some() {
            mesh = mesh.with_faces(self.faces.iter().map(|f| f.label).collect())?;
        }
        if !uv.is_empty() {
            mesh = mesh.with_uvs(uv)?;
        }
        if !normals.is_empty() {
            mesh = mesh.with_normals(normals)?;
        }
        Ok(mesh)
    }
}

// Edges are traversed in face order so the hash table seed never affects
// candidate selection. Each edge stores its forward and reverse face.
struct Topology {
    edges: Vec<(Edge, [usize; 2])>,
    /// Directed according to the sole incident triangle.
    boundary: Vec<(Edge, usize)>,
    neighbors: Vec<Vec<usize>>,
    star: Vec<Vec<usize>>,
    pinned: Vec<bool>,
}

impl Topology {
    fn new(surface: &Surface) -> Result<Self, GeometryError> {
        let count = surface.points.len();
        let mut topo = Self {
            edges: Vec::new(),
            boundary: Vec::new(),
            neighbors: vec![Vec::new(); count],
            star: vec![Vec::new(); count],
            pinned: vec![false; count],
        };
        let mut indices = HashMap::new();
        for (i, face) in surface.faces.iter().enumerate() {
            let [a, b, c] = face.ids();
            for (u, v) in [(a, b), (b, c), (c, a)] {
                topo.star[u].push(i);
                topo.neighbors[u].push(v);
                let key = edge(u, v);
                let index = *indices.entry(key).or_insert_with(|| {
                    topo.edges.push((key, [usize::MAX; 2]));
                    topo.edges.len() - 1
                });
                let slot = &mut topo.edges[index].1[usize::from(u > v)];
                if *slot != usize::MAX || u == v {
                    return Err(Invalid("non-manifold remeshing neighborhood"));
                }
                *slot = i;
            }
        }
        // Keep only two-sided edges in the collapse and flip candidates.
        // Each boundary edge needs its missing reverse neighbor explicitly.
        topo.edges.retain(|&([a, b], pair)| {
            let (u, v, face) = match pair {
                [usize::MAX, i] => (b, a, i),
                [i, usize::MAX] => (a, b, i),
                _ => return true,
            };
            topo.boundary.push(([u, v], face));
            topo.neighbors[v].push(u);
            topo.pinned[u] = true;
            topo.pinned[v] = true;
            false
        });
        for &[a, b] in &surface.features {
            topo.pinned[a] = true;
            topo.pinned[b] = true;
        }
        Ok(topo)
    }
}

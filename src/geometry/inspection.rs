//! Non-destructive geometric inspection of triangle meshes.
mod nesting;
pub(super) mod predicates;
mod topology;
mod walls;
mod weld;

pub use walls::{WallInspection, WallOptions, WallSample};

use super::{GeometryError, Invalid, Mesh, Vec3, validate::TriangleTree};
use glam::DVec3;
use std::collections::HashMap;

/// Resource limits are hard errors, except for the diagnostic sample count.
#[derive(Clone, Copy, Debug)]
pub struct InspectionOptions {
    /// Local-space radius for merging nearby positions. Zero welds exact matches.
    pub weld_tolerance: f64,
    /// Maximum examples retained per diagnostic category.
    pub max_examples: usize,
    /// Maximum candidate pairs in each search (welding, intersections, nesting).
    pub max_pair_checks: usize,
    pub max_triangles: usize,
    pub max_vertices: usize,
    pub max_shells: usize,
}

impl Default for InspectionOptions {
    fn default() -> Self {
        Self {
            weld_tolerance: 0.,
            max_examples: 16,
            max_pair_checks: 20_000_000,
            max_triangles: 1_000_000,
            max_vertices: 3_000_000,
            max_shells: 4096,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "cli",
    derive(serde::Serialize),
    serde(rename_all = "snake_case")
)]
pub enum IntersectionKind {
    NonCoplanar,
    CoplanarOverlap,
    CoplanarContact,
}

#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "cli", derive(serde::Serialize))]
pub struct Intersection {
    /// Original triangle ordinals, independent of CAD labels.
    pub triangles: [usize; 2],
    pub kind: IntersectionKind,
}

/// All IDs refer to the source mesh. Welded edges use representative vertex IDs.
#[derive(Default, Clone, Debug)]
#[cfg_attr(feature = "cli", derive(serde::Serialize))]
pub struct InspectionExamples {
    pub degenerate_faces: Vec<usize>,
    /// First occurrence and later duplicate, independent of winding.
    pub duplicate_faces: Vec<[usize; 2]>,
    pub boundary_edges: Vec<[u32; 2]>,
    pub inconsistent_edges: Vec<[u32; 2]>,
    pub non_manifold_edges: Vec<[u32; 2]>,
    pub non_manifold_vertices: Vec<u32>,
    pub self_intersections: Vec<Intersection>,
}

/// Edge-connected component of nondegenerate triangles.
#[derive(Default, Clone, Debug)]
#[cfg_attr(feature = "cli", derive(serde::Serialize))]
pub struct ShellInfo {
    pub first_triangle: usize,
    pub vertices: usize,
    pub edges: usize,
    pub triangles: usize,
    pub boundary_edges: usize,
    pub boundary_loops: usize,
    pub non_manifold_edges: usize,
    pub non_manifold_vertices: usize,
    pub inconsistent_edges: usize,
    pub self_intersections: usize,
    pub euler_characteristic: i64,
    pub genus: Option<usize>,
    pub closed: bool,
    /// Whether a coherent face winding is possible on this manifold.
    pub orientable: bool,
    pub area: f64,
    pub signed_volume: f64,
    /// Available for closed, consistently oriented, intersection-free meshes.
    pub nesting_depth: Option<usize>,
    /// Even depths require outward winding, odd depths inward winding.
    pub inverted: bool,
}

/// Geometric diagnostics in local units after the requested position weld.
#[derive(Default, Clone, Debug)]
#[cfg_attr(feature = "cli", derive(serde::Serialize))]
pub struct MeshInspection {
    pub input_vertices: usize,
    /// Number of distinct representatives after welding.
    pub welded_vertices: usize,
    pub max_weld_distance: f64,
    pub triangles: usize,
    pub degenerate_faces: usize,
    pub duplicate_faces: usize,
    pub edges: usize,
    pub boundary_edges: usize,
    pub boundary_loops: usize,
    pub non_manifold_edges: usize,
    pub non_manifold_vertices: usize,
    pub inconsistent_edges: usize,
    /// Illegal contacts or intersections, including coplanar overlaps.
    pub self_intersections: usize,
    pub coplanar_overlaps: usize,
    pub coplanar_contacts: usize,
    pub inverted_shells: usize,
    pub area: f64,
    /// Sum of oriented tetrahedral volumes. Interpret as a material
    /// volume only after checking [`Self::is_printable`].
    pub signed_volume: f64,
    /// Number of overlapping triangle bounds submitted to the narrow phase.
    pub pair_checks: usize,
    pub shells: Vec<ShellInfo>,
    pub examples: InspectionExamples,
}

impl MeshInspection {
    /// Topological two-manifold, allowing boundaries and independent of winding.
    pub fn is_manifold(&self) -> bool {
        !self.shells.is_empty()
            && self.degenerate_faces == 0
            && self.duplicate_faces == 0
            && self.non_manifold_edges == 0
            && self.non_manifold_vertices == 0
    }

    /// Closed topological manifold with no additional surface contacts.
    pub fn is_watertight(&self) -> bool {
        self.is_manifold() && self.boundary_edges == 0 && self.self_intersections == 0
    }

    /// Geometric preflight for a consistently oriented material boundary.
    /// Use [`inspect_mesh_with_walls`] to check sampled thickness as well.
    /// Verify clearances and other constraints for your manufacturing process.
    pub fn is_printable(&self) -> bool {
        self.is_watertight()
            && self.inconsistent_edges == 0
            && self.inverted_shells == 0
            && self
                .shells
                .iter()
                .all(|s| s.nesting_depth.is_some() && s.signed_volume != 0.)
    }
}

struct Face {
    ids: [u32; 3],
    source: usize,
    area: f64,
}
impl Face {
    fn points(&self, mesh: &Mesh) -> [Vec3; 3] {
        self.ids.map(|j| mesh.positions()[j as usize])
    }
    fn precise(&self, mesh: &Mesh) -> [DVec3; 3] {
        self.points(mesh).map(|p| p.as_dvec3())
    }
}

fn example<T>(list: &mut Vec<T>, item: T, opt: InspectionOptions) {
    if list.len() < opt.max_examples {
        list.push(item);
    }
}

/// Inspect geometry without modifying the input. Invalid geometry produces
/// a report. Invalid options and exhausted search budgets produce errors.
/// Degenerate triangles are excluded from adjacency and intersection tests.
/// Duplicates are retained, so coincident faces count as coplanar overlaps.
///
/// ```
/// use ironshot::{geometry::{cuboid, inspect_mesh, InspectionOptions}, glam::Vec3};
/// let cube = cuboid(Vec3::splat(2.))?;
/// let report = inspect_mesh(&cube, InspectionOptions::default())?;
/// assert!(report.is_printable());
/// assert_eq!(report.shells[0].genus, Some(0));
/// assert_eq!(report.signed_volume, 8.);
/// # Ok::<(), ironshot::geometry::GeometryError>(())
/// ```
pub fn inspect_mesh(
    mesh: &Mesh,
    options: InspectionOptions,
) -> Result<MeshInspection, GeometryError> {
    Ok(analyze(mesh, options, None)?.0)
}

/// Inspect topology and sample inward normal chords through the welded solid.
///
/// A missing wall report means the topology check failed. Check
/// [`WallInspection::passes`] to require both valid geometry and sufficient
/// sampled thickness. No finite set of rays certifies a global minimum.
///
/// ```
/// use ironshot::{geometry::{cuboid, inspect_mesh_with_walls, WallOptions}, glam::vec3};
/// let plate = cuboid(vec3(7., 4., 0.75))?;
/// let (surface, walls) = inspect_mesh_with_walls(
///     &plate, Default::default(), WallOptions::new(1.),
/// )?;
/// assert!(surface.is_printable());
/// let walls = walls.unwrap();
/// assert!(!walls.passes());
/// assert_eq!(walls.minimum.unwrap().thickness, 0.75);
/// # Ok::<(), ironshot::geometry::GeometryError>(())
/// ```
pub fn inspect_mesh_with_walls(
    mesh: &Mesh,
    options: InspectionOptions,
    walls: WallOptions,
) -> Result<(MeshInspection, Option<WallInspection>), GeometryError> {
    walls.validate()?;
    analyze(mesh, options, Some(walls))
}

fn analyze(
    mesh: &Mesh,
    options: InspectionOptions,
    walls: Option<WallOptions>,
) -> Result<(MeshInspection, Option<WallInspection>), GeometryError> {
    if !options.weld_tolerance.is_finite() || options.weld_tolerance < 0. {
        return Err(Invalid("weld tolerance must be finite and nonnegative"));
    }
    if mesh.indices().len() > options.max_triangles
        || mesh.positions().len() > options.max_vertices
        || mesh.indices().len() > usize::MAX / 3
        || mesh.positions().len() > u32::MAX as usize
    {
        return Err(Invalid(
            "inspection input exceeds vertex or triangle budget",
        ));
    }
    let mut report = MeshInspection {
        input_vertices: mesh.positions().len(),
        triangles: mesh.indices().len(),
        ..Default::default()
    };
    let faces = prepare(mesh, options, &mut report)?;
    if faces.is_empty() {
        return Ok((report, None));
    }
    let shells = topology::analyze(mesh, &faces, options, &mut report)?;
    let tree = TriangleTree::new(faces.iter().enumerate().map(|(i, f)| (i, f.points(mesh))));
    intersections(mesh, &faces, &shells, options, &mut report, &tree)?;
    // Release the global index before building per-shell containment trees
    // unless wall sampling needs it again.
    let probes = walls.map(|settings| (settings, tree));
    if report.is_watertight() && report.inconsistent_edges == 0 {
        nesting::classify(mesh, &faces, &shells, options, &mut report)?;
    }
    let measurements = match probes {
        Some((settings, tree)) if report.is_printable() => {
            Some(walls::sample(mesh, &faces, &tree, options, settings)?)
        }
        _ => None,
    };
    Ok((report, measurements))
}

fn prepare(
    mesh: &Mesh,
    opt: InspectionOptions,
    report: &mut MeshInspection,
) -> Result<Vec<Face>, GeometryError> {
    let welded = weld::representatives(mesh.positions(), opt, report)?;
    let mut faces = Vec::with_capacity(mesh.indices().len());
    let mut seen = HashMap::new();
    for (i, triangle) in mesh.indices().iter().enumerate() {
        let ids = triangle.map(|j| welded[j as usize]);
        let area =
            0.5 * predicates::normal(ids.map(|j| mesh.positions()[j as usize].as_dvec3())).length();
        if area == 0. {
            report.degenerate_faces += 1;
            example(&mut report.examples.degenerate_faces, i, opt);
            continue;
        }
        let mut key = ids;
        key.sort_unstable();
        let first = *seen.entry(key).or_insert(i);
        if first != i {
            report.duplicate_faces += 1;
            example(&mut report.examples.duplicate_faces, [first, i], opt);
        }
        faces.push(Face {
            ids,
            source: i,
            area,
        });
    }
    Ok(faces)
}

fn intersections(
    mesh: &Mesh,
    faces: &[Face],
    shell: &[usize],
    opt: InspectionOptions,
    report: &mut MeshInspection,
    tree: &TriangleTree,
) -> Result<(), GeometryError> {
    let nodes = opt
        .max_pair_checks
        .saturating_add(faces.len())
        .saturating_mul(64);
    tree.pairs(nodes, |i, j| {
        if report.pair_checks >= opt.max_pair_checks {
            return Err(Invalid("triangle pair inspection budget exceeded"));
        }
        report.pair_checks += 1;
        let Some(kind) = predicates::intersection(faces[i].precise(mesh), faces[j].precise(mesh))
        else {
            return Ok(());
        };
        report.self_intersections += 1;
        match kind {
            IntersectionKind::CoplanarOverlap => report.coplanar_overlaps += 1,
            IntersectionKind::CoplanarContact => report.coplanar_contacts += 1,
            IntersectionKind::NonCoplanar => {}
        }
        report.shells[shell[i]].self_intersections += 1;
        if shell[i] != shell[j] {
            report.shells[shell[j]].self_intersections += 1;
        }
        let mut triangles = [faces[i].source, faces[j].source];
        triangles.sort_unstable();
        example(
            &mut report.examples.self_intersections,
            Intersection { triangles, kind },
            opt,
        );
        Ok(())
    })
}

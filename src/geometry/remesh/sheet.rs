//! The sheet entry points allow open, consistently wound two-manifolds.
//! The solid entry points continue to reject every unwelded boundary.
use super::{
    Domain, GeometryError, Invalid, Mesh, RemeshOptions, Remeshed, Surface, Topology, Vec3,
    check_grid, rebuild,
};
use crate::geometry::validate::check_intersections;

#[cfg(test)]
mod tests;

/// Validate a triangle sheet after welding exactly coincident positions.
///
/// Each edge requires one incident triangle on a boundary, or two with
/// opposite directions in the interior. Each vertex requires a single
/// connected fan. Rejects zero-area faces, T-junctions and self-intersections.
/// Multiple disjoint sheets and closed shells can coexist in one mesh.
pub fn validate_sheet(mesh: &Mesh) -> Result<(), GeometryError> {
    signature(mesh).map(drop)
}

/// Remesh an open CAD sheet using a uniform target edge length. Both outer
/// and inner trim loops remain open. Long boundary segments can be split
/// unless [`RemeshOptions::split_boundary_edges`] is disabled.
/// See [`remesh_sheet_adaptive`] for sizing and feature preservation.
///
/// ```
/// use ironshot::{Mesh, geometry::{remesh_sheet, validate_sheet, RemeshOptions}};
/// use ironshot::glam::Vec3;
/// let sheet = Mesh::new(
///     vec![Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y],
///     vec![[0, 1, 2], [0, 2, 3]],
/// )?;
/// let result = remesh_sheet(&sheet, 0.25, RemeshOptions::default())?;
/// assert!(result.stats.splits > 0);
/// validate_sheet(&result.mesh)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn remesh_sheet(
    mesh: &Mesh,
    target_edge: f32,
    options: RemeshOptions,
) -> Result<Remeshed, GeometryError> {
    remesh_sheet_adaptive(mesh, options, |_| target_edge)
}

/// Remesh sheets with a positive, finite target edge length at each sampled
/// model-space position. Boundary and crease vertices stay fixed, including
/// inserted segment midpoints. Only interior vertices can move or collapse.
/// CAD face labels, split normals and UV seams follow [`super::remesh_adaptive`].
///
/// Both input and output must pass [`validate_sheet`]. The number of trim
/// loops and Euler characteristic are checked for each connected component.
pub fn remesh_sheet_adaptive(
    mesh: &Mesh,
    options: RemeshOptions,
    target: impl Fn(Vec3) -> f32,
) -> Result<Remeshed, GeometryError> {
    rebuild(mesh, options, target, Domain::Sheet)
}

// Components can be reordered by edge contractions. Compare topology as
// a sorted set of pairs with multiplicities.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Component {
    loops: usize,
    euler: i64,
}

pub(super) fn signature(mesh: &Mesh) -> Result<Vec<Component>, GeometryError> {
    check_grid(mesh.positions().len(), 1)?;
    let surface = Surface::welded(mesh);
    let topology = Topology::new(&surface)?;
    inspect(mesh, &surface, &topology)
}

pub(super) fn inspect(
    mesh: &Mesh,
    surface: &Surface,
    topology: &Topology,
) -> Result<Vec<Component>, GeometryError> {
    for triangle in mesh.indices() {
        let [a, b, c] = triangle.map(|i| mesh.positions()[i as usize]);
        if (b - a).cross(c - a).try_normalize().is_none() {
            return Err(Invalid("degenerate or unrepresentable sheet triangle"));
        }
    }

    let mut next = vec![None; surface.points.len()];
    for &([a, b], _) in &topology.boundary {
        if next[a].replace(b).is_some() {
            return Err(Invalid("sheet boundaries meet at a vertex"));
        }
    }
    check_fans(surface, topology, &next)?;
    check_intersections(mesh)?;
    components(topology, next)
}

// The directed edges opposite a vertex form its link. An interior link
// must be one cycle. A boundary link must be one path from the outgoing
// trim edge to the incoming one. This catches pinches even if every edge
// independently has the correct number of incident faces.
fn check_fans(
    surface: &Surface,
    topology: &Topology,
    boundary: &[Option<usize>],
) -> Result<(), GeometryError> {
    let mut successor = vec![None; surface.points.len()];
    for (v, star) in topology.star.iter().enumerate() {
        for &i in star {
            let [_, a, b] = surface.faces[i].from(v);
            successor[a.id] = Some(b.id);
        }
        let first = boundary[v].unwrap_or(topology.neighbors[v][0]);
        let mut current = first;
        for _ in star {
            current = successor[current]
                .take()
                .ok_or(Invalid("disconnected sheet vertex fan"))?;
        }
        if (current == first) != boundary[v].is_none() {
            return Err(Invalid("non-manifold sheet vertex"));
        }
    }
    Ok(())
}

fn components(
    topology: &Topology,
    mut boundary: Vec<Option<usize>>,
) -> Result<Vec<Component>, GeometryError> {
    let mut visited = vec![false; topology.star.len()];
    let mut result = Vec::new();
    let mut stack = Vec::new();
    for start in 0..visited.len() {
        if visited[start] {
            continue;
        }
        stack.push(start);
        visited[start] = true;
        let (mut vertices, mut degree, mut corners) = (0i64, 0i64, 0i64);
        let mut loops = 0;
        while let Some(i) = stack.pop() {
            vertices += 1;
            degree += topology.neighbors[i].len() as i64;
            corners += topology.star[i].len() as i64;
            for &j in &topology.neighbors[i] {
                if !visited[j] {
                    visited[j] = true;
                    stack.push(j);
                }
            }
            if boundary[i].is_some() {
                loops += 1;
                let mut j = i;
                while let Some(next) = boundary[j].take() {
                    j = next;
                }
                if j != i {
                    return Err(Invalid("broken sheet boundary chain"));
                }
            }
        }
        result.push(Component {
            loops,
            euler: vertices - degree / 2 + corners / 3,
        });
    }
    result.sort_unstable();
    Ok(result)
}

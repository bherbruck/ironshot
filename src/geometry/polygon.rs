//! Shared constrained triangulation for caps. Boundary edges are preserved
//! exactly, including each subdivision of a collinear edge.
use super::{GeometryError, Invalid, Vec2, Vec3, check_grid};
use glam::{DVec2, DVec3};
use spade::{
    ConstrainedDelaunayTriangulation, DelaunayTriangulation, Point2, Triangulation,
    handles::FixedVertexHandle,
};
use std::ops::Range;

pub(super) struct Profile {
    pub points: Vec<DVec2>,
    pub rings: Vec<Range<usize>>,
}

impl Profile {
    pub fn new(outline: &[Vec2], holes: &[&[Vec2]]) -> Result<Self, GeometryError> {
        let total = holes
            .iter()
            .fold(outline.len(), |n, hole| n.saturating_add(hole.len()));
        check_grid(total, 1)?;
        let mut points = Vec::with_capacity(total);
        let mut rings = Vec::new();
        for ring in std::iter::once(outline).chain(holes.iter().copied()) {
            let start = points.len();
            for &p in ring {
                if !p.is_finite() {
                    return Err(Invalid("polygon vertices must be finite"));
                }
                if points.len() == start || points.last() != Some(&p.as_dvec2()) {
                    points.push(p.as_dvec2());
                }
            }
            if points.get(start) == points.last() && points.len() > start {
                points.pop();
            }
            let path = &mut points[start..];
            if path.len() < 3 {
                return Err(Invalid("each contour needs at least three vertices"));
            }
            let origin = path[0];
            let area: f64 = path[1..]
                .windows(2)
                .map(|w| (w[0] - origin).perp_dot(w[1] - origin))
                .sum();
            if area == 0. {
                return Err(Invalid("zero-area contour"));
            }
            // Material always lies to the left of a directed contour.
            if (area > 0.) != rings.is_empty() {
                path.reverse();
            }
            rings.push(start..points.len());
        }
        Ok(Self { points, rings })
    }

    pub fn triangles(&self) -> Result<Vec<[u32; 3]>, GeometryError> {
        triangulate(&self.points, &self.rings)
    }
}

/// All contours must be oriented with material to their left.
pub(super) fn triangulate(
    points: &[DVec2],
    rings: &[Range<usize>],
) -> Result<Vec<[u32; 3]>, GeometryError> {
    let vertices = points.iter().map(|p| Point2::new(p.x, p.y)).collect();
    let dt = DelaunayTriangulation::<Point2<f64>>::bulk_load_stable(vertices)
        .map_err(|_| Invalid("invalid polygon coordinate"))?;
    if dt.num_vertices() != points.len() || dt.num_inner_faces() == 0 {
        return Err(Invalid("coincident vertices or collinear polygon"));
    }
    let mut cdt = ConstrainedDelaunayTriangulation::from(dt);
    let mut next = Vec::with_capacity(points.len());
    for ring in rings {
        next.extend(ring.start + 1..ring.end);
        next.push(ring.start);
    }
    let vertex = FixedVertexHandle::from_index;
    for (a, &b) in next.iter().enumerate() {
        // A crossing returns no edge. A vertex lying in the interior of
        // another contour edge causes a split into two or more edges.
        if cdt.try_add_constraint(vertex(a), vertex(b)).len() != 1 {
            return Err(Invalid("polygon edges cross, overlap, or touch"));
        }
    }
    // Flood the material connected to the first outer edge. Check *every*
    // boundary edge while walking. This rejects outside and nested holes,
    // and avoids point-in-polygon guesses on nearly degenerate triangles.
    let invalid = || Invalid("holes must lie strictly inside the outline and be disjoint");
    let first = cdt
        .get_edge_from_neighbors(vertex(0), vertex(1))
        .and_then(|edge| edge.face().as_inner())
        .ok_or_else(invalid)?;
    let mut visited = vec![false; cdt.num_all_faces()];
    let mut stack = vec![first];
    let mut boundary = 0;
    let mut triangles = Vec::new();
    while let Some(face) = stack.pop() {
        if std::mem::replace(&mut visited[face.index()], true) {
            continue;
        }
        triangles.push(face.vertices().map(|v| v.index() as u32));
        for edge in face.adjacent_edges() {
            if edge.is_constraint_edge() {
                if next[edge.from().index()] != edge.to().index() {
                    return Err(invalid());
                }
                boundary += 1;
            } else {
                stack.push(edge.rev().face().as_inner().ok_or_else(invalid)?);
            }
        }
    }
    if boundary != points.len() || triangles.len() != points.len() - 2 + 2 * (rings.len() - 1) {
        return Err(invalid());
    }
    Ok(triangles)
}

/// Project a planar end ring onto a local orthonormal basis. Computing area
/// about a nearby origin avoids cancellation on translated sections.
pub(super) fn cap(ring: &[Vec3]) -> Result<(Vec3, Vec<[u32; 3]>), GeometryError> {
    let origin = ring[0].as_dvec3();
    let local: Vec<_> = ring.iter().map(|p| p.as_dvec3() - origin).collect();
    let normal = local
        .windows(2)
        .map(|w| w[0].cross(w[1]))
        .sum::<DVec3>()
        .try_normalize()
        .ok_or(Invalid("degenerate loft cap"))?;
    let tolerance = local.iter().map(|p| p.length()).fold(0., f64::max) * 1e-5
        + origin.abs().max_element() * f64::from(f32::EPSILON);
    if local.iter().any(|p| normal.dot(*p).abs() > tolerance) {
        return Err(Invalid("loft cap must be planar"));
    }
    let x = normal.any_orthonormal_vector();
    let y = normal.cross(x);
    let points: Vec<_> = local
        .iter()
        .map(|p| DVec2::new(p.dot(x), p.dot(y)))
        .collect();
    let triangles = triangulate(&points, std::slice::from_ref(&(0..ring.len())))?;
    Ok((normal.as_vec3(), triangles))
}

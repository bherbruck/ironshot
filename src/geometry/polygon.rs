//! Constrained triangulation shared by extrusion and sweep caps.
//! Every segment, including a collinear subdivision, remains a mesh edge.
use super::{GeometryError, Invalid, Vec2, Vec3, check_grid};
use glam::{DVec2, DVec3};
use spade::{
    ConstrainedDelaunayTriangulation, DelaunayTriangulation, Point2, Triangulation,
    handles::FixedVertexHandle,
};
use std::ops::Range;

/// One boundary of a [`Profile`]. Entries retain the input contour order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contour {
    /// Index of the immediately enclosing contour. Outermost contours have none.
    pub parent: Option<usize>,
    /// Number of surrounding boundaries, starting at zero.
    pub depth: usize,
    /// Number of edges after removing consecutive and closing duplicates.
    pub edges: usize,
}

impl Contour {
    /// Odd-depth contours enclose voids. Even-depth contours begin new solids.
    pub fn is_hole(self) -> bool {
        self.depth % 2 == 1
    }
}

/// A validated collection of simple XY contours filled by the even-odd rule.
/// Outlines, holes, islands and holes in islands may appear in any order
/// and either winding. Nested contours can be arbitrarily deep. Boundaries
/// must not cross, touch or overlap.
///
/// ```
/// use ironshot::geometry::{Profile, rounded_rectangle};
/// let rectangle = |width| rounded_rectangle(width, width, 0., 0);
/// let outer = rectangle(10.)?;
/// let bore = rectangle(8.)?;
/// let island = rectangle(6.)?;
/// let drill = rectangle(2.)?;
/// let sketch = Profile::from_contours(&[&bore, &drill, &outer, &island])?;
/// assert_eq!(sketch.component_count(), 2);
/// assert_eq!(sketch.area(), 68.);
/// assert_eq!(sketch.contours()[1].parent, Some(3));
/// let part = sketch.extrude(1.5)?;
/// # Ok::<(), ironshot::geometry::GeometryError>(())
/// ```
#[derive(Clone, Debug)]
pub struct Profile {
    pub(super) points: Vec<DVec2>,
    pub(super) rings: Vec<Range<usize>>,
    pub(super) triangles: Vec<[u32; 3]>,
    contours: Vec<Contour>,
}

impl Profile {
    /// Construct and triangulate once, ready to extrude or sweep repeatedly.
    pub fn from_contours(contours: &[&[Vec2]]) -> Result<Self, GeometryError> {
        Self::build(contours.iter().copied())
    }

    /// The explicit outer + holes APIs intentionally reject a misplaced
    /// hole instead of silently turning it into a second solid.
    pub(super) fn new(outline: &[Vec2], holes: &[&[Vec2]]) -> Result<Self, GeometryError> {
        let profile = Self::build(std::iter::once(outline).chain(holes.iter().copied()))?;
        if profile.contours[0].parent.is_some()
            || profile.contours[1..]
                .iter()
                .any(|ring| ring.parent != Some(0))
        {
            return Err(Invalid(
                "holes must lie strictly inside the outline and be disjoint",
            ));
        }
        Ok(profile)
    }

    fn build<'a>(paths: impl Iterator<Item = &'a [Vec2]> + Clone) -> Result<Self, GeometryError> {
        let total = paths
            .clone()
            .fold(0usize, |n, ring| n.saturating_add(ring.len()));
        if total == 0 {
            return Err(Invalid("at least one nonempty contour is required"));
        }
        check_grid(total, 1)?;
        let mut points = Vec::with_capacity(total);
        let mut rings = Vec::new();
        for ring in paths {
            let start = points.len();
            for &p in ring {
                if !p.is_finite() {
                    return Err(Invalid("polygon vertices must be finite"));
                }
                if points.len() == start || points.last() != Some(&p.as_dvec2()) {
                    points.push(p.as_dvec2());
                }
            }
            if points.len() > start && points.get(start) == points.last() {
                points.pop();
            }
            if points.len() - start < 3 {
                return Err(Invalid("each contour needs at least three vertices"));
            }
            rings.push(start..points.len());
        }

        let Layout {
            contours,
            reverse,
            mut triangles,
        } = classify(&points, &rings)?;
        if reverse.iter().any(|&v| v) {
            // Preserve contour IDs while normalizing material to the left.
            let mut remap: Vec<_> = (0..points.len() as u32).collect();
            for (range, flip) in rings.iter().zip(reverse) {
                if flip {
                    points[range.clone()].reverse();
                    remap[range.clone()].reverse();
                }
            }
            for tri in &mut triangles {
                *tri = tri.map(|i| remap[i as usize]);
            }
        }
        Ok(Self {
            points,
            rings,
            triangles,
            contours,
        })
    }

    /// Boundary hierarchy in input order.
    pub fn contours(&self) -> &[Contour] {
        &self.contours
    }

    /// Vertices in normalized order, counterclockwise for material and
    /// clockwise for holes. Index into [`Self::contours`] with the same ID.
    pub fn contour_points(&self, index: usize) -> Option<impl ExactSizeIterator<Item = Vec2> + '_> {
        let ring = self.rings.get(index)?;
        Some(self.points[ring.clone()].iter().map(|p| p.as_vec2()))
    }

    /// Resolve a side or bevel face label from a textured extrusion or
    /// sweep into (contour ID, starting vertex in [`Self::contour_points`]).
    /// The final edge wraps to vertex zero. Caps and unknown labels return None.
    pub fn side_edge(&self, label: u32) -> Option<(usize, usize)> {
        let edge = label.checked_sub(2)? as usize;
        let contour = self.rings.partition_point(|ring| ring.end <= edge);
        Some((contour, edge - self.rings.get(contour)?.start))
    }

    /// Number of disconnected solids, including islands inside holes.
    pub fn component_count(&self) -> usize {
        self.contours.iter().filter(|ring| !ring.is_hole()).count()
    }

    /// Separate the solids for independent materials or animation. Each
    /// result includes its outer contour's original index and direct holes.
    pub fn components(&self) -> Result<Vec<(usize, Profile)>, GeometryError> {
        let mut children = vec![Vec::new(); self.contours.len()];
        for (index, ring) in self.contours.iter().enumerate() {
            if let Some(parent) = ring.parent
                && ring.is_hole()
            {
                children[parent].push(index);
            }
        }
        let mut results = Vec::with_capacity(self.component_count());
        for (index, ring) in self.contours.iter().enumerate() {
            if ring.is_hole() {
                continue;
            }
            let points: Vec<Vec<_>> = std::iter::once(index)
                .chain(children[index].iter().copied())
                .map(|i| self.contour_points(i).unwrap().collect())
                .collect();
            let part = Self::build(points.iter().map(Vec::as_slice))?;
            results.push((index, part));
        }
        Ok(results)
    }

    /// Net material area, in squared model units. Sum positive triangle
    /// areas to avoid cancellation across thin walls far from the origin.
    pub fn area(&self) -> f64 {
        self.triangles
            .iter()
            .map(|tri| {
                let [a, b, c] = tri.map(|i| self.points[i as usize]);
                (b - a).perp_dot(c - a) * 0.5
            })
            .sum()
    }

    /// Total cut length, including hole and island perimeters.
    pub fn perimeter(&self) -> f64 {
        self.rings
            .iter()
            .map(|range| {
                let p = &self.points[range.clone()];
                p.windows(2).map(|e| e[0].distance(e[1])).sum::<f64>()
                    + p[0].distance(p[p.len() - 1])
            })
            .sum()
    }

    /// A valid bevel cannot change nesting or flip any boundary.
    pub(super) fn offset_cap(&self, points: &[DVec2]) -> Result<Vec<[u32; 3]>, GeometryError> {
        let layout = classify(points, &self.rings)?;
        if layout.contours != self.contours || layout.reverse.iter().any(|&flip| flip) {
            return Err(Invalid("bevel changes contour nesting or orientation"));
        }
        Ok(layout.triangles)
    }
}

struct Layout {
    contours: Vec<Contour>,
    reverse: Vec<bool>,
    triangles: Vec<[u32; 3]>,
}

const INVALID: &str = "contours must be simple and may not touch or intersect";

/// Each open region has a unique innermost contour. Crossing its own
/// boundary exits to the parent. Crossing any other boundary enters a child.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Region {
    owner: Option<usize>,
    layers: usize,
}

impl Region {
    fn filled(self) -> bool {
        self.layers % 2 == 1
    }

    fn across(
        self,
        id: usize,
        links: &mut [Option<Contour>],
        edges: usize,
    ) -> Result<Self, GeometryError> {
        if self.owner == Some(id) {
            let current = links[id].ok_or(Invalid(INVALID))?;
            return Ok(Self {
                owner: current.parent,
                layers: current.depth,
            });
        }
        let next = Contour {
            parent: self.owner,
            depth: self.layers,
            edges,
        };
        if links[id].is_some_and(|known| known != next) {
            return Err(Invalid(INVALID));
        }
        links[id] = Some(next);
        Ok(Self {
            owner: Some(id),
            layers: self.layers + 1,
        })
    }
}

/// Traverse the dual triangulation from the exterior. This avoids picking
/// test points or relying on polygon centroids for deeply concave contours.
fn classify(points: &[DVec2], rings: &[Range<usize>]) -> Result<Layout, GeometryError> {
    let vertices = points.iter().map(|p| Point2::new(p.x, p.y)).collect();
    let dt = DelaunayTriangulation::<Point2<f64>>::bulk_load_stable(vertices)
        .map_err(|_| Invalid("invalid polygon coordinate"))?;
    if dt.num_vertices() != points.len() || dt.num_inner_faces() == 0 {
        return Err(Invalid("coincident vertices or collinear polygon"));
    }
    let mut cdt = ConstrainedDelaunayTriangulation::from(dt);
    let mut owners = Vec::with_capacity(points.len());
    let vertex = FixedVertexHandle::from_index;
    for (id, ring) in rings.iter().enumerate() {
        for a in ring.clone() {
            let b = if a + 1 == ring.end { ring.start } else { a + 1 };
            // A crossing returns no edge. A vertex lying in the interior
            // of a constraint would split it into two or more edges.
            if cdt.try_add_constraint(vertex(a), vertex(b)).len() != 1 {
                return Err(Invalid(INVALID));
            }
            owners.push(id);
        }
    }
    let mut links = vec![None; rings.len()];
    let mut reverse = vec![None; rings.len()];
    let mut regions = vec![None; cdt.num_all_faces()];
    regions[cdt.outer_face().index()] = Some(Region {
        owner: None,
        layers: 0,
    });
    // The hull edges are clockwise, with the exterior to their left.
    let mut stack: Vec<_> = cdt.convex_hull().collect();
    let mut triangles = Vec::new();
    while let Some(edge) = stack.pop() {
        let source = regions[edge.face().index()].ok_or(Invalid(INVALID))?;
        let target = if edge.is_constraint_edge() {
            let a = edge.from().index();
            let b = edge.to().index();
            let id = owners[a];
            let ring = &rings[id];
            let forward = b == if a + 1 == ring.end { ring.start } else { a + 1 };
            let flip = source.filled() != forward;
            if reverse[id].is_some_and(|known| known != flip) {
                return Err(Invalid(INVALID));
            }
            reverse[id] = Some(flip);
            source.across(id, &mut links, ring.len())?
        } else {
            source
        };
        let face = edge.rev().face();
        let slot = &mut regions[face.index()];
        if let Some(known) = slot {
            if *known != target {
                return Err(Invalid(INVALID));
            }
            continue;
        }
        *slot = Some(target);
        let inner = face.as_inner().ok_or(Invalid(INVALID))?;
        if target.filled() {
            triangles.push(inner.vertices().map(|v| v.index() as u32));
        }
        stack.extend(inner.adjacent_edges());
    }
    let contours = links
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or(Invalid(INVALID))?;
    let reverse = reverse
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or(Invalid(INVALID))?;
    let holes = contours.iter().filter(|r| r.is_hole()).count();
    let solids = contours.len() - holes;
    if triangles.len() != points.len() + 2 * holes - 2 * solids {
        return Err(Invalid(INVALID));
    }
    Ok(Layout {
        contours,
        reverse,
        triangles,
    })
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
    let triangles = classify(&points, std::slice::from_ref(&(0..ring.len())))?.triangles;
    Ok((normal.as_vec3(), triangles))
}

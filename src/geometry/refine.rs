//! Loop subdivision and adaptive micro-displacement adapted from Bloodshot's
//! mesh3d_ops and displace3d. Both preserve triangle provenance and UV charts.
use super::{GeometryError, Invalid, Mesh, Vec2, Vec3, check_grid};
use crate::texture::TextureMap;
use std::collections::HashMap;

type Edge = (u32, u32);

fn key(a: u32, b: u32) -> Edge {
    (a.min(b), a.max(b))
}

// Map UV chart duplicates to a common geometric control vertex. Attribute
// vertices stay separate throughout refinement so interpolation never
// crosses a texture seam.
fn weld(positions: &[Vec3]) -> Vec<u32> {
    let mut roots = HashMap::new();
    positions
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let k = p.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() });
            *roots.entry(k).or_insert(i as u32)
        })
        .collect()
}

#[derive(Default, Clone, Copy)]
struct Neighbors {
    sum: Vec3,
    degree: u32,
    rim: Vec3,
    boundary: u32,
}

impl Neighbors {
    fn even(self, p: Vec3) -> Vec3 {
        match self.boundary {
            2 => p * 0.75 + self.rim * 0.125,
            0 if self.degree >= 3 => {
                let n = self.degree as f32;
                let beta = if self.degree == 3 {
                    3. / 16.
                } else {
                    3. / (8. * n)
                };
                p * (1. - n * beta) + self.sum * beta
            }
            _ => p,
        }
    }
}

struct Stencil {
    roots: Vec<u32>,
    even: Vec<Vec3>,
    odd: HashMap<Edge, Vec3>,
}

impl Stencil {
    fn new(surface: &Surface) -> Result<Self, GeometryError> {
        let points = &surface.points;
        let roots = weld(points);
        let mut links = HashMap::new();
        // Visit edges in face order. Iterating hash buckets instead would
        // change rounding in the sum of adjacent vertex coordinates.
        let mut edges = Vec::new();
        for face in &surface.triangles {
            let [a, b, c] = face.map(|i| roots[i as usize]);
            for (i, j, other) in [(a, b, c), (b, c, a), (c, a, b)] {
                if i == j {
                    return Err(Invalid("collapsed control edge"));
                }
                let edge = key(i, j);
                let (opposites, count) = links.entry(edge).or_insert((Vec3::ZERO, 0));
                if *count == 0 {
                    edges.push(edge);
                }
                if *count == 2 {
                    return Err(Invalid("non-manifold Loop edge"));
                }
                *opposites += points[other as usize];
                *count += 1;
            }
        }
        let mut adjacency = vec![Neighbors::default(); points.len()];
        let mut odd = HashMap::with_capacity(edges.len());
        for (a, b) in edges {
            let (opposite, count) = links[&(a, b)];
            let ends = points[a as usize] + points[b as usize];
            let midpoint = if count == 2 {
                ends * 0.375 + opposite * 0.125
            } else {
                ends * 0.5
            };
            odd.insert((a, b), midpoint);
            for (i, j) in [(a, b), (b, a)] {
                let n = &mut adjacency[i as usize];
                n.sum += points[j as usize];
                n.degree += 1;
                if count == 1 {
                    n.rim += points[j as usize];
                    n.boundary += 1;
                }
            }
        }
        let even = roots
            .iter()
            .map(|&i| adjacency[i as usize].even(points[i as usize]))
            .collect();
        Ok(Self { roots, even, odd })
    }
}

struct Surface {
    points: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    labels: Vec<u32>,
    uvs: Option<Vec<Vec2>>,
}

impl Surface {
    fn from_mesh(mesh: &Mesh) -> Result<Self, GeometryError> {
        check_grid(mesh.positions().len(), 1)?;
        Ok(Self {
            points: mesh.positions().to_vec(),
            triangles: mesh.indices().to_vec(),
            labels: (0..mesh.indices().len()).map(|i| mesh.face(i)).collect(),
            uvs: mesh.uvs().map(<[_]>::to_vec),
        })
    }

    fn normals(&self, roots: &[u32]) -> Result<Vec<Vec3>, GeometryError> {
        let mut sums = vec![Vec3::ZERO; self.points.len()];
        for tri in &self.triangles {
            let [a, b, c] = tri.map(|i| self.points[i as usize]);
            let n = (b - a).cross(c - a);
            for &i in tri {
                sums[roots[i as usize] as usize] += n;
            }
        }
        roots
            .iter()
            .map(|&i| {
                sums[i as usize]
                    .try_normalize()
                    .ok_or(Invalid("unused vertex or undefined surface normal"))
            })
            .collect()
    }

    fn finish(self) -> Result<Mesh, GeometryError> {
        let normals = self.normals(&weld(&self.points))?;
        let mesh = Mesh::new(self.points, self.triangles)?
            .with_faces(self.labels)?
            .with_normals(normals)?;
        Ok(if let Some(uvs) = self.uvs {
            mesh.with_uvs(uvs)?
        } else {
            mesh
        })
    }

    fn refine(
        &mut self,
        target: f32,
        limit: usize,
        stencil: Option<Stencil>,
    ) -> Result<bool, GeometryError> {
        let mut midpoints = HashMap::new();
        let mut triangles = Vec::new();
        let mut labels = Vec::new();
        let mut midpoint = |a: u32, b: u32| {
            let (i, j) = (a as usize, b as usize);
            let (p, q) = (self.points[i], self.points[j]);
            if stencil.is_none() && p.distance_squared(q) <= target * target {
                return None;
            }
            Some(*midpoints.entry(key(a, b)).or_insert_with(|| {
                let index = self.points.len() as u32;
                let point = match &stencil {
                    Some(s) => s.odd[&key(s.roots[i], s.roots[j])],
                    None => p * 0.5 + q * 0.5,
                };
                self.points.push(point);
                if let Some(uv) = &mut self.uvs {
                    uv.push(uv[i] * 0.5 + uv[j] * 0.5);
                }
                index
            }))
        };
        for (&face, &label) in self.triangles.iter().zip(&self.labels) {
            let [a, b, c] = face;
            // Rotating a triangle cyclically preserves its winding. Group
            // split edges first so each split count needs only one template.
            let edges = [midpoint(a, b), midpoint(b, c), midpoint(c, a)];
            let count = edges.iter().flatten().count();
            if triangles.len() + count + 1 > limit {
                return Err(Invalid("refinement triangle budget exceeded"));
            }
            labels.extend(std::iter::repeat_n(label, count + 1));
            split_triangle(face, edges, |t| triangles.push(t));
        }
        check_grid(self.points.len(), 1)?;
        if let Some(s) = stencil {
            self.points[..s.even.len()].copy_from_slice(&s.even);
        }
        self.triangles = triangles;
        self.labels = labels;
        Ok(!midpoints.is_empty())
    }
}

/// Apply the conforming template for the subset of marked edges.
pub(super) fn split_triangle<T: Copy>(
    mut corners: [T; 3],
    mut edges: [Option<T>; 3],
    mut emit: impl FnMut([T; 3]),
) {
    let count = edges.iter().flatten().count();
    while edges[..count].iter().any(Option::is_none) {
        edges.rotate_left(1);
        corners.rotate_left(1);
    }
    let [a, b, c] = corners;
    match edges {
        [Some(x), Some(y), Some(z)] => [[a, x, z], [x, b, y], [z, y, c], [x, y, z]]
            .into_iter()
            .for_each(emit),
        [Some(x), Some(y), None] => [[a, x, c], [x, b, y], [x, y, c]].into_iter().for_each(emit),
        [Some(x), None, None] => [[a, x, c], [x, b, c]].into_iter().for_each(emit),
        _ => emit(corners),
    }
}

/// Apply Loop subdivision with Warren interior weights and interpolated
/// boundary creases. Four children inherit each parent triangle's CAD label.
/// Existing UVs remain fixed, with linear interpolation along chart edges.
/// Coincident control points are treated as welded geometry. Normals are
/// rebuilt, and tangent-space maps can derive their frame from the new UVs.
pub fn subdivide_loop(mesh: &Mesh, levels: u32) -> Result<Mesh, GeometryError> {
    if levels == 0 {
        return Ok(mesh.clone());
    }
    let mut count = mesh.indices().len();
    for _ in 0..levels {
        count = count.saturating_mul(4);
        if count > 4_000_000 {
            return Err(Invalid("Loop subdivision exceeds four million triangles"));
        }
    }
    let mut surface = Surface::from_mesh(mesh)?;
    for _ in 0..levels {
        let stencil = Stencil::new(&surface)?;
        surface.refine(0., count, Some(stencil))?;
    }
    surface.finish()
}

/// Adaptive midpoint refinement performed before displacement.
#[derive(Clone, Copy, Debug)]
pub struct Displacement {
    /// Split edges longer than this many local units. Zero skips splitting.
    pub target_edge: f32,
    pub max_levels: u32,
    pub max_triangles: usize,
}

impl Default for Displacement {
    fn default() -> Self {
        Self {
            target_edge: 0.,
            max_levels: 4,
            max_triangles: 1_000_000,
        }
    }
}

/// Move vertices along smooth normals by the signed local distance returned
/// by `height(position, uv)`. Heights at exactly coincident UV seam vertices
/// are averaged, keeping split charts in contact. Face labels survive splits.
///
/// ```
/// use ironshot::geometry::{Displacement, displace, subdivide_loop, torus};
/// let blank = subdivide_loop(&torus(2., 0.4, 48, 8)?, 1)?;
/// let options = Displacement { target_edge: 0.08, ..Default::default() };
/// let ribbed = displace(&blank, options, |p, _| 0.02 * (24. * p.z.atan2(p.x)).cos())?;
/// assert!(ribbed.indices().len() > blank.indices().len());
/// # Ok::<(), ironshot::geometry::GeometryError>(())
/// ```
pub fn displace(
    mesh: &Mesh,
    options: Displacement,
    height: impl Fn(Vec3, Option<Vec2>) -> f32,
) -> Result<Mesh, GeometryError> {
    if !options.target_edge.is_finite()
        || options.target_edge < 0.
        || mesh.indices().len() > options.max_triangles
    {
        return Err(Invalid("invalid displacement refinement limits"));
    }
    let mut surface = Surface::from_mesh(mesh)?;
    if options.target_edge > 0. {
        for _ in 0..options.max_levels {
            if !surface.refine(options.target_edge, options.max_triangles, None)? {
                break;
            }
        }
    }
    let roots = weld(&surface.points);
    let normals = surface.normals(&roots)?;
    let mut samples = vec![(0., 0u32); roots.len()];
    for (i, &root) in roots.iter().enumerate() {
        let amount = height(surface.points[i], surface.uvs.as_ref().map(|uv| uv[i]));
        if !amount.is_finite() {
            return Err(Invalid("nonfinite displacement"));
        }
        let (sum, count) = &mut samples[root as usize];
        *sum += amount;
        *count += 1;
    }
    for (i, &root) in roots.iter().enumerate() {
        let (sum, count) = samples[root as usize];
        surface.points[i] += normals[i] * (sum / count as f32);
    }
    surface.finish()
}

/// Displace from the linear red channel, honoring the texture's UV transform
/// and wrap mode. Signed distance equals `(red - midlevel) * scale`.
pub fn displace_height(
    mesh: &Mesh,
    map: &TextureMap,
    scale: f32,
    midlevel: f32,
    options: Displacement,
) -> Result<Mesh, GeometryError> {
    if mesh.uvs().is_none() {
        return Err(Invalid("height mapping requires mesh UVs"));
    }
    displace(mesh, options, |_, uv| {
        (map.sample_data(uv.unwrap()).x - midlevel) * scale
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texture::Texture;

    fn sheet() -> Mesh {
        Mesh::new(
            vec![Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y],
            vec![[0, 1, 2], [0, 2, 3]],
        )
        .unwrap()
        .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y])
        .unwrap()
        .with_faces(vec![17, 51])
        .unwrap()
    }

    #[test]
    fn loop_weights_uvs_and_parent_labels_are_stable() {
        let refined = subdivide_loop(&sheet(), 1).unwrap();
        assert_eq!(refined.positions().len(), 9);
        assert_eq!(refined.indices().len(), 8);
        assert_eq!(refined.positions()[0], Vec3::new(0.125, 0.125, 0.));
        assert_eq!(refined.uvs().unwrap()[0], Vec2::ZERO);
        assert_eq!(refined.uvs().unwrap()[4], Vec2::X * 0.5);
        assert_eq!(refined.uvs().unwrap()[6], Vec2::splat(0.5));
        assert_eq!(refined.face(3), 17);
        assert_eq!(refined.face(4), 51);
        assert!(refined.normals().unwrap().iter().all(|n| *n == Vec3::Z));
        assert!(subdivide_loop(&sheet(), 100).is_err());
    }

    #[test]
    fn loop_valence_three_uses_warren_weights() {
        let tetra = Mesh::new(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z],
            vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        )
        .unwrap();
        let m = subdivide_loop(&tetra, 1).unwrap();
        assert_eq!(m.positions()[0], Vec3::splat(3. / 16.));
        assert_eq!(m.positions()[4], Vec3::new(0.125, 0.375, 0.125));
        assert_eq!(m.face(15), 3);
        assert_eq!(m.indices().len(), 16);
    }

    #[test]
    fn adaptive_split_shares_diagonal_and_interpolates_uvs() {
        let options = Displacement {
            target_edge: 1.1,
            ..Default::default()
        };
        let m = displace(&sheet(), options, |_, uv| uv.unwrap().x).unwrap();
        assert_eq!(m.positions().len(), 5);
        assert_eq!(m.positions()[4], Vec3::splat(0.5));
        assert_eq!(m.indices().len(), 4);
        assert_eq!(m.face(1), 17);
        assert_eq!(m.face(2), 51);
        let budget = Displacement {
            max_triangles: 3,
            ..options
        };
        assert!(displace(&sheet(), budget, |_, _| 0.).is_err());
        assert!(displace(&sheet(), options, |_, _| f32::NAN).is_err());
    }

    #[test]
    fn seam_displacement_preserves_distinct_charts() {
        let m = Mesh::new(
            vec![
                Vec3::ZERO,
                Vec3::X,
                Vec3::X + Vec3::Y,
                Vec3::ZERO,
                Vec3::X + Vec3::Y,
                Vec3::Y,
            ],
            vec![[0, 1, 2], [3, 4, 5]],
        )
        .unwrap()
        .with_uvs(vec![
            Vec2::ZERO,
            Vec2::ZERO,
            Vec2::ZERO,
            Vec2::ONE,
            Vec2::ONE,
            Vec2::ONE,
        ])
        .unwrap();
        let shifted = displace(
            &m,
            Displacement {
                target_edge: 1.1,
                ..Default::default()
            },
            |_, uv| uv.unwrap().x,
        )
        .unwrap();
        for (a, b) in [(0, 3), (2, 4), (6, 7)] {
            assert_eq!(shifted.positions()[a], shifted.positions()[b]);
            assert_eq!(shifted.positions()[a].z, 0.5);
            assert_ne!(shifted.uvs().unwrap()[a], shifted.uvs().unwrap()[b]);
        }
        let m = subdivide_loop(&m, 2).unwrap();
        assert_eq!(m.positions()[0], m.positions()[3]);
    }

    #[test]
    fn displacement_uses_linear_data_and_requires_uvs() {
        let map = TextureMap::new(Texture::from_rgba8(1, 1, vec![128, 16, 90, 255]).unwrap());
        let m = displace_height(&sheet(), &map, 0.2, 0.25, Default::default()).unwrap();
        assert!((m.positions()[2].z - (128. / 255. - 0.25) * 0.2).abs() < 1e-6);
        let cube = crate::geometry::cuboid(Vec3::ONE).unwrap();
        assert!(displace_height(&cube, &map, 1., 0., Default::default()).is_err());
    }

    #[test]
    fn all_split_patterns_preserve_area_and_winding() {
        let pts = vec![Vec3::ZERO, Vec3::X * 2., Vec3::Y];
        for (limit, expected) in [(3., 1), (2.1, 2), (1.5, 3), (0.8, 4)] {
            for face in [[0, 1, 2], [1, 2, 0], [2, 0, 1]] {
                let mesh = Mesh::new(pts.clone(), vec![face]).unwrap();
                let options = Displacement {
                    target_edge: limit,
                    max_levels: 1,
                    ..Default::default()
                };
                let refined = displace(&mesh, options, |_, _| 0.).unwrap();
                assert_eq!(refined.indices().len(), expected);
                let mut area = 0.;
                for tri in refined.indices() {
                    let [a, b, c] = tri.map(|i| refined.positions()[i as usize]);
                    let signed = (b - a).cross(c - a).z * 0.5;
                    assert!(signed > 0.);
                    area += signed;
                }
                assert_eq!(area, 1.);
            }
        }
    }
}

//! Geometric edge bevels based on Bloodshot's mesh3d_bevel.
use super::{GeometryError, Invalid, Mesh, Vec2, Vec3, check_grid, vec2};
use std::collections::HashMap;

/// Settings for [`bevel`].
#[derive(Clone, Copy, Debug)]
pub struct BevelOptions {
    /// Inset distance measured across each incident face.
    pub width: f32,
    /// One flat chamfer or 2..=16 samples around each rounded edge.
    pub segments: u32,
    /// Only bevel edges with a greater angle between face normals.
    pub angle_degrees: f32,
}

impl Default for BevelOptions {
    fn default() -> Self {
        Self {
            width: 0.01,
            segments: 1,
            angle_degrees: 30.,
        }
    }
}

fn key(p: Vec3) -> [u32; 3] {
    p.to_array().map(|x| if x == 0. { 0 } else { x.to_bits() })
}

fn next(h: usize) -> usize {
    h / 3 * 3 + (h + 1) % 3
}
fn prev(h: usize) -> usize {
    h / 3 * 3 + (h + 2) % 3
}

const MANIFOLD: &str = "expected a consistently wound, closed two-manifold";
const COLLAPSE: &str = "bevel collapses a triangle, reduce its width";

/// One directed edge per triangle corner. Welding only exact positions
/// means a small intentional gap is never closed by a distance tolerance.
struct Topology {
    p: Vec<Vec3>,
    normals: Vec<Vec3>,
    twin: Vec<usize>,
    fans: Vec<Vec<usize>>,
}

impl Topology {
    fn new(mesh: &Mesh) -> Result<Self, GeometryError> {
        let mut ids = HashMap::new();
        let mut source = Vec::new();
        let mut p = Vec::new();
        let mut fans = Vec::<Vec<usize>>::new();
        let mut normals = Vec::new();
        for tri in mesh.indices() {
            let [a, b, c] = tri.map(|i| mesh.positions()[i as usize]);
            normals.push(
                (b - a)
                    .cross(c - a)
                    .try_normalize()
                    .ok_or(Invalid(MANIFOLD))?,
            );
            for point in [a, b, c] {
                let id = *ids.entry(key(point)).or_insert_with(|| {
                    fans.push(Vec::new());
                    fans.len() - 1
                });
                fans[id].push(p.len());
                source.push(id);
                p.push(point);
            }
        }
        let mut links = HashMap::new();
        for (i, &a) in source.iter().enumerate() {
            if links.insert((a, source[next(i)]), i).is_some() {
                return Err(Invalid(MANIFOLD));
            }
        }
        let mut twin = Vec::with_capacity(p.len());
        for (i, &a) in source.iter().enumerate() {
            twin.push(*links.get(&(source[next(i)], a)).ok_or(Invalid(MANIFOLD))?);
        }
        // A single closed fan must surround each manifold vertex.
        for fan in &mut fans {
            let first = fan[0];
            let mut current = first;
            for (i, e) in fan.iter_mut().enumerate() {
                if i != 0 && current == first {
                    return Err(Invalid(MANIFOLD));
                }
                *e = current;
                current = twin[prev(current)];
            }
            if current != first || fan.len() < 3 {
                return Err(Invalid(MANIFOLD));
            }
        }
        Ok(Self {
            p,
            normals,
            twin,
            fans,
        })
    }

    fn direction(&self, h: usize) -> Vec3 {
        (self.p[next(h)] - self.p[h]).normalize()
    }

    fn corner(&self, a: usize, b: usize, width: f32) -> Result<Vec3, GeometryError> {
        let left = self.normals[a / 3].cross(self.direction(a));
        let right = self.direction(b).cross(self.normals[self.twin[b] / 3]);
        let axis = (left + right).try_normalize().ok_or(Invalid(COLLAPSE))?;
        let distance = width / axis.dot(left);
        let q = self.p[a] + axis * distance;
        if !q.is_finite() || q == self.p[a] || distance <= 0. {
            return Err(Invalid(COLLAPSE));
        }
        Ok(q)
    }
}

pub(super) fn validate_topology(mesh: &Mesh) -> Result<(), GeometryError> {
    Topology::new(mesh).map(drop)
}

/// The support point on the original edge sets the tangents of this
/// quarter ellipse. Endpoints are shared exactly with the inset faces.
fn arc(a: Vec3, b: Vec3, support: Vec3, segments: usize) -> Vec<Vec3> {
    let mut result = Vec::with_capacity(segments + 1);
    result.push(a);
    for i in 1..segments {
        let t = std::f32::consts::FRAC_PI_2 * i as f32 / segments as f32;
        let (s, c) = t.sin_cos();
        result.push(support + (a - support) * (1. - s) + (b - support) * (1. - c));
    }
    result.push(b);
    result
}

#[derive(Default)]
struct Output {
    points: Vec<Vec3>,
    labels: Vec<u32>,
    uvs: Vec<Vec2>,
    normals: Vec<Vec3>,
}

impl Output {
    fn triangle(&mut self, p: [Vec3; 3], uv: [Vec2; 3], label: u32) -> Result<(), GeometryError> {
        let [a, b, c] = p;
        let normal = (b - a)
            .cross(c - a)
            .try_normalize()
            .ok_or(Invalid(COLLAPSE))?;
        check_grid(self.labels.len() + 1, 3)?;
        self.points.extend(p);
        self.normals.extend([normal; 3]);
        self.labels.push(label);
        self.uvs.extend(uv);
        Ok(())
    }

    fn corner_patch(
        &mut self,
        ring: &[Vec3],
        origin: Vec3,
        label: u32,
        rounded: bool,
    ) -> Result<(), GeometryError> {
        if let &[a, b, c] = ring {
            return self.triangle([a, b, c], [Vec2::ZERO, Vec2::X, Vec2::Y], label);
        }
        let mut center =
            origin + ring.iter().map(|p| *p - origin).sum::<Vec3>() / ring.len() as f32;
        if rounded {
            center = center.lerp(origin, 0.25);
        }
        let mut prev = *ring.last().unwrap();
        for &p in ring {
            self.triangle(
                [center, prev, p],
                [Vec2::splat(0.5), Vec2::ZERO, Vec2::X],
                label,
            )?;
            prev = p;
        }
        Ok(())
    }

    fn finish(mut self, rounded: bool) -> Result<Mesh, GeometryError> {
        if rounded {
            // Average across coincident UV seams but keep steep corners.
            let mut groups: HashMap<_, Vec<Vec3>> = HashMap::new();
            for (&point, &normal) in self.points.iter().zip(&self.normals) {
                groups.entry(key(point)).or_default().push(normal);
            }
            for (&point, normal) in self.points.iter().zip(&mut self.normals) {
                let sum = groups[&key(point)]
                    .iter()
                    .filter(|n| n.dot(*normal) > 0.5)
                    .copied()
                    .sum::<Vec3>();
                *normal = sum.normalize();
            }
        }
        let triangles = (0..self.points.len() as u32)
            .step_by(3)
            .map(|i| [i, i + 1, i + 2])
            .collect();
        Ok(Mesh::new(self.points, triangles)?
            .with_uvs(self.uvs)?
            .with_normals(self.normals)?
            .with_faces(self.labels)?)
    }
}

/// Chamfer or round sharp edges of a closed triangle mesh. Coincident
/// vertices on UV and normal seams are joined for topology. Original
/// triangles keep their face labels and UVs. Each new strip and corner
/// inherits a neighboring face label and gets its own texture chart.
///
/// Sharp edges ending in a smooth fan taper to a point. The generated
/// surface is checked for local inversions and self-intersections.
pub fn bevel(mesh: &Mesh, options: BevelOptions) -> Result<Mesh, GeometryError> {
    let BevelOptions {
        width,
        segments,
        angle_degrees,
    } = options;
    if !width.is_finite()
        || width < 0.
        || !(1..=16).contains(&segments)
        || !(0.0..=180.).contains(&angle_degrees)
    {
        return Err(Invalid(
            "invalid bevel width, segment count or threshold angle",
        ));
    }
    if width == 0. {
        return Ok(mesh.clone());
    }
    let segments = segments as usize;
    check_grid(mesh.indices().len(), 3)?;
    let topo = Topology::new(mesh)?;
    let threshold = angle_degrees.to_radians().cos() - 1e-6;
    let sharp = |h: usize| topo.normals[h / 3].dot(topo.normals[topo.twin[h] / 3]) < threshold;
    let sharp_count = (0..topo.p.len()).filter(|&h| sharp(h)).count();
    if sharp_count == 0 {
        return Ok(mesh.clone());
    }
    check_grid(sharp_count, segments + 1)?;
    let mut points = topo.p.clone();
    let mut profiles = vec![Vec::new(); points.len()];
    let mut out = Output::default();
    for fan in &topo.fans {
        let breaks: Vec<_> = (0..fan.len()).filter(|&i| sharp(fan[i])).collect();
        let k = breaks.len();
        let origin = topo.p[fan[0]];
        if k < 2 {
            if k == 1 {
                profiles[fan[breaks[0]]] = vec![origin; segments + 1];
            }
            continue;
        }
        // Each sector between consecutive sharp edges shares one inset
        // corner, including sectors cut into multiple triangles.
        let mut corners = Vec::with_capacity(k);
        for (i, &start) in breaks.iter().enumerate() {
            let stop = breaks[(i + 1) % k];
            let point = topo.corner(fan[start], fan[stop], width)?;
            corners.push(point);
            let mut j = start;
            while j != stop {
                points[fan[j]] = point;
                j = (j + 1) % fan.len();
            }
        }
        let mut ring = Vec::new();
        for (i, &start) in breaks.iter().enumerate() {
            let h = fan[start];
            if k == 2 && i == 1 {
                profiles[h] = profiles[fan[breaks[0]]].iter().rev().copied().collect();
                continue;
            }
            let a = corners[(i + k - 1) % k];
            let b = corners[i];
            let d = topo.direction(h);
            let support = if k == 2 {
                origin
            } else {
                origin + d * ((a - origin).dot(d) + (b - origin).dot(d)) * 0.5
            };
            let profile = arc(a, b, support, segments);
            ring.extend_from_slice(&profile[..segments]);
            profiles[h] = profile;
        }
        if k >= 3 {
            out.corner_patch(&ring, origin, mesh.face(fan[0] / 3), segments > 1)?;
        }
    }

    for (i, tri) in mesh.indices().iter().enumerate() {
        let p = [0, 1, 2].map(|j| points[i * 3 + j]);
        if (p[1] - p[0]).cross(p[2] - p[0]).dot(topo.normals[i]) <= 0. {
            return Err(Invalid(COLLAPSE));
        }
        let uv = mesh
            .uvs()
            .map_or([Vec2::ZERO; 3], |uv| tri.map(|k| uv[k as usize]));
        out.triangle(p, uv, mesh.face(i))?;
    }
    for (h, &twin) in topo.twin.iter().enumerate() {
        if h > twin || !sharp(h) {
            continue;
        }
        // Two simultaneous edge inversions can preserve a face normal.
        // Check the strip ends as well as the inset triangle winding.
        let axis = topo.p[twin] - topo.p[h];
        if (points[next(h)] - points[h]).dot(axis) <= 0.
            || (points[twin] - points[next(twin)]).dot(axis) <= 0.
        {
            return Err(Invalid(COLLAPSE));
        }
        let length = axis.length();
        let label = mesh.face(h / 3);
        for i in 0..segments {
            let a = profiles[h][i];
            let b = profiles[twin][segments - i];
            let c = profiles[twin][segments - i - 1];
            let d = profiles[h][i + 1];
            let u = width * i as f32 / segments as f32;
            let v = width * (i + 1) as f32 / segments as f32;
            if b != c {
                out.triangle(
                    [a, b, c],
                    [vec2(0., u), vec2(length, u), vec2(length, v)],
                    label,
                )?;
            }
            if a != d {
                out.triangle(
                    [a, c, d],
                    [vec2(0., u), vec2(length, v), vec2(0., v)],
                    label,
                )?;
            }
        }
    }
    let mesh = out.finish(segments > 1)?;
    super::validate_solid(&mesh)?;
    Ok(mesh)
}

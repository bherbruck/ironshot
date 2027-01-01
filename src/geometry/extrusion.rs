//! Polygon tools adapted from Bloodshot's mesh3d_extrude.
use super::polygon::{self, Profile};
use super::{FRAC_PI_2, GeometryError, Invalid, Mesh, Vec2, check_grid, positive, vec2};
use glam::{DVec2, Vec3};

/// Rounded rectangle centered at the origin, ordered counterclockwise in XY.
/// A zero radius or zero subdivisions yields the four sharp corners. The
/// radius saturates at half the shorter side, producing a stadium or circle.
pub fn rounded_rectangle(
    width: f32,
    height: f32,
    radius: f32,
    corner_segments: u32,
) -> Result<Vec<Vec2>, GeometryError> {
    positive(&[width, height])?;
    if !radius.is_finite() || radius < 0. {
        return Err(Invalid("corner radius must be finite and nonnegative"));
    }
    let half = vec2(width, height) * 0.5;
    let radius = radius.min(half.min_element());
    let signs = [Vec2::ONE, vec2(-1., 1.), -Vec2::ONE, vec2(1., -1.)];
    if radius == 0. || corner_segments == 0 {
        return Ok(signs.map(|s| s * half).to_vec());
    }
    check_grid(corner_segments as usize, 4)?;
    let axes = [Vec2::X, Vec2::Y, -Vec2::X, -Vec2::Y];
    let mut points = Vec::new();
    for (i, sign) in signs.into_iter().enumerate() {
        let center = sign * (half - radius);
        let start = axes[i];
        let end = axes[(i + 1) % 4];
        points.push(center + start * radius);
        for j in 1..corner_segments {
            let (s, c) = (FRAC_PI_2 * j as f32 / corner_segments as f32).sin_cos();
            points.push(center + (c * start + s * end) * radius);
        }
        points.push(center + end * radius);
    }
    points.dedup();
    if points.first() == points.last() {
        points.pop();
    }
    Ok(points)
}

/// Extrude a simple XY polygon between Z = ±depth/2 with sharp edges.
/// Either winding works, and a repeated closing point is optional.
/// For through-holes use [`extrude_with_holes`].
pub fn extrude(profile: &[Vec2], depth: f32) -> Result<Mesh, GeometryError> {
    extrude_with_holes(profile, &[], depth)
}

/// Sharp, welded extrusion with any number of disjoint through-holes.
/// All contours may be concave. Their winding is normalized automatically.
/// Holes must lie strictly inside the outline and cannot touch or nest.
/// The caps use constrained Delaunay triangulation with no added vertices.
pub fn extrude_with_holes(
    outline: &[Vec2],
    holes: &[&[Vec2]],
    depth: f32,
) -> Result<Mesh, GeometryError> {
    positive(&[depth, depth * 0.5])?;
    let profile = Profile::new(outline, holes)?;
    let n = profile.points.len();
    check_grid(n, 2)?;
    let cap = profile.triangles()?;
    let mut positions = Vec::with_capacity(n * 2);
    for z in [-0.5 * depth, 0.5 * depth] {
        positions.extend(profile.points.iter().map(|p| p.as_vec2().extend(z)));
    }
    let mut triangles = Vec::with_capacity(2 * (n + cap.len()));
    let top = n as u32;
    for ring in &profile.rings {
        for i in ring.clone() {
            let j = if i + 1 == ring.end { ring.start } else { i + 1 };
            let (i, j) = (i as u32, j as u32);
            triangles.extend([[i, j, j + top], [i, j + top, i + top]]);
        }
    }
    for [a, b, c] in cap {
        triangles.extend([[c, b, a], [a + top, b + top, c + top]]);
    }
    Ok(Mesh::new(positions, triangles)?)
}

/// Options for [`extrude_polygon`]. Lengths are measured in scene units.
#[derive(Clone, Copy, Debug)]
pub struct ExtrudeOptions {
    pub depth: f32,
    /// Cap inset and axial height of the bevel on the outside contour.
    pub bevel: f32,
    /// One gives a 45° chamfer, 2..=16 a sampled quarter-circle fillet.
    pub bevel_segments: u32,
    /// Independent hole bevel. None reuses the outside bevel.
    pub hole_bevel: Option<f32>,
    /// Texture repeats per scene unit on both the caps and the sidewalls.
    pub uv_scale: f32,
    /// Center on Z=0. If false the bottom cap lies on Z=0.
    pub centered: bool,
}

impl Default for ExtrudeOptions {
    fn default() -> Self {
        Self {
            depth: 1.,
            bevel: 0.,
            bevel_segments: 1,
            hole_bevel: None,
            uv_scale: 1.,
            centered: true,
        }
    }
}

impl ExtrudeOptions {
    fn width(self, index: usize) -> f32 {
        if index == 0 {
            self.bevel
        } else {
            self.hole_bevel.unwrap_or(self.bevel)
        }
    }
}

/// Intersect consecutive parallel offsets. Rings are already oriented with
/// solid material on the left, so a positive inset also enlarges bores.
fn inset(profile: &Profile, options: ExtrudeOptions) -> Result<Vec<DVec2>, GeometryError> {
    let mut points = Vec::with_capacity(profile.points.len());
    for (index, ring) in profile.rings.iter().enumerate() {
        let path = &profile.points[ring.clone()];
        let width = f64::from(options.width(index));
        let n = path.len();
        for (i, &p) in path.iter().enumerate() {
            let prev = (p - path[(i + n - 1) % n]).normalize().perp();
            let next = (path[(i + 1) % n] - p).normalize().perp();
            let bisector = prev + next;
            let offset = if width == 0. {
                p
            } else {
                p + bisector * (width / bisector.dot(next))
            };
            // Validate what the renderer will actually see after rounding.
            let rounded = offset.as_vec2().as_dvec2();
            if !rounded.is_finite() || (width > 0. && rounded == p) {
                return Err(Invalid("bevel cannot be represented at this scale"));
            }
            points.push(rounded);
        }
        let shifted = &points[ring.clone()];
        for i in 0..n {
            let j = (i + 1) % n;
            if (shifted[j] - shifted[i]).dot(path[j] - path[i]) <= 0. {
                return Err(Invalid("bevel collapses a contour edge"));
            }
        }
    }
    Ok(points)
}

#[derive(Default)]
struct Surface {
    points: Vec<Vec3>,
    normals: Vec<Vec3>,
    uvs: Vec<Vec2>,
    triangles: Vec<[u32; 3]>,
    faces: Vec<u32>,
}

impl Surface {
    fn quad(&mut self, face: u32, reverse: bool) {
        let i = self.points.len() as u32 - 4;
        for mut tri in [[i, i + 1, i + 2], [i + 2, i + 1, i + 3]] {
            if reverse {
                tri.swap(0, 1);
            }
            self.triangles.push(tri);
            self.faces.push(face);
        }
    }

    fn finish(self) -> Result<Mesh, GeometryError> {
        for tri in &self.triangles {
            let [a, b, c] = tri.map(|i| self.points[i as usize]);
            let normal = (b - a).cross(c - a);
            if tri
                .iter()
                .any(|&i| normal.dot(self.normals[i as usize]) <= 0.)
            {
                return Err(Invalid("bevel would collapse or invert a triangle"));
            }
        }
        Ok(Mesh::new(self.points, self.triangles)?
            .with_normals(self.normals)?
            .with_uvs(self.uvs)?
            .with_faces(self.faces)?)
    }
}

/// Textured plate with cutouts and optional bevels around the front and
/// back rims. Accepts either winding. Disjoint holes must be strictly
/// inside the outer contour. Invalid or collapsing offsets return an error.
/// Vertical corners use miter joins. Flat caps and side charts split
/// vertices at normal and UV seams but meet at identical positions.
///
/// Face labels 0 and 1 identify the bottom and top respectively. Side
/// labels begin at 2 and follow contour edge order after normalizing the
/// outline to counterclockwise and holes to clockwise. Each bevel strip
/// carries its side's label.
pub fn extrude_polygon(
    outline: &[Vec2],
    holes: &[&[Vec2]],
    options: ExtrudeOptions,
) -> Result<Mesh, GeometryError> {
    let half = options.depth * 0.5;
    positive(&[half, options.uv_scale])?;
    if !(1..=16).contains(&options.bevel_segments)
        || [options.width(0), options.width(1)]
            .iter()
            .any(|&w| !(0.0..half).contains(&w))
    {
        return Err(Invalid(
            "bevel needs 1..=16 segments and a width in [0, depth/2)",
        ));
    }
    let profile = Profile::new(outline, holes)?;
    let segments = options.bevel_segments;
    let bevel = options.width(0) > 0. || (!holes.is_empty() && options.width(1) > 0.);
    let per_vertex = 6 + if bevel {
        4 * (segments as usize + 1)
    } else {
        0
    };
    check_grid(profile.points.len(), per_vertex)?;
    let original = profile.triangles()?;
    let cap = inset(&profile, options)?;
    let triangles = if bevel {
        polygon::triangulate(&cap, &profile.rings)?
    } else {
        original
    };
    let mut mesh = Surface::default();
    let center = if options.centered { 0. } else { half };
    let scale = options.uv_scale;
    for sign in [-1., 1.] {
        let base = mesh.points.len() as u32;
        for p in &cap {
            let p = p.as_vec2();
            mesh.points.push(p.extend(center + sign * half));
            mesh.normals.push(sign * Vec3::Z);
            mesh.uvs.push(vec2(p.x * sign, -p.y) * scale);
        }
        for &tri in &triangles {
            let [a, b, c] = tri.map(|i| i + base);
            mesh.triangles
                .push(if sign > 0. { [a, b, c] } else { [c, b, a] });
            mesh.faces.push(u32::from(sign > 0.));
        }
    }
    for (index, ring) in profile.rings.iter().enumerate() {
        let width = options.width(index);
        let wall = half - width;
        let mut distance = 0.;
        for i in ring.clone() {
            let j = if i + 1 == ring.end { ring.start } else { i + 1 };
            let face = i as u32 + 2;
            let edge = profile.points[j] - profile.points[i];
            let normal = (-edge.normalize().perp()).as_vec2().extend(0.);
            let ends = [(i, distance as f32), (j, (distance + edge.length()) as f32)];
            distance += edge.length();
            for sign in [-1., 1.] {
                for (k, u) in ends {
                    mesh.points
                        .push(profile.points[k].as_vec2().extend(center + sign * wall));
                    mesh.normals.push(normal);
                    mesh.uvs.push(vec2(u, -sign * wall) * scale);
                }
            }
            mesh.quad(face, false);
            if width == 0. {
                continue;
            }
            for sign in [-1., 1.] {
                for step in 0..=segments {
                    let angle = FRAC_PI_2 * (step as f32 / segments as f32);
                    let (s, c) = if step == segments {
                        (1., 0.)
                    } else {
                        angle.sin_cos()
                    };
                    let (ns, nc) = if segments == 1 { (1., 1.) } else { (s, c) };
                    let z = if step == segments {
                        half
                    } else {
                        wall + width * s
                    };
                    let length = if segments == 1 {
                        width * std::f32::consts::SQRT_2 * step as f32
                    } else {
                        width * angle
                    };
                    for (k, u) in ends {
                        let p = if step == 0 {
                            profile.points[k]
                        } else if step == segments {
                            cap[k]
                        } else {
                            profile.points[k].lerp(cap[k], 1. - f64::from(c))
                        };
                        mesh.points.push(p.as_vec2().extend(center + sign * z));
                        mesh.normals.push(nc * normal + sign * ns * Vec3::Z);
                        mesh.uvs.push(vec2(u, -sign * (wall + length)) * scale);
                    }
                    if step > 0 {
                        mesh.quad(face, sign < 0.);
                    }
                }
            }
        }
    }
    mesh.finish()
}

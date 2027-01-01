//! Tessellated curve geometry for fibers and ribbons. Based on Bloodshot's
//! sweep3d and ribbon3d, with a shared draw mesh across multiple paths.
use super::{GeometryError, Invalid, Mesh, TAU, Vec2, Vec3, check_grid};
use glam::Quat;

#[derive(Debug, Clone, Copy)]
pub struct StrandPoint {
    pub position: Vec3,
    /// Radius for fibers or half-width for ribbons. Must be positive.
    pub radius: f32,
}

#[derive(Debug, Clone, Copy)]
pub enum StrandProfile {
    /// Open tube with a split UV seam and smooth radial normals.
    Tube { sides: u32 },
    /// Parabolic crown height in multiples of the local half-width.
    /// Use an odd column count to sample the crest at the center.
    Ribbon { columns: u32, crown: f32 },
}

#[derive(Debug, Clone, Copy)]
pub struct StrandOptions {
    pub profile: StrandProfile,
    /// Samples per span of the Catmull-Rom centerline.
    pub steps: u32,
    /// Initial width direction, projected onto the first normal plane.
    pub wide: Vec3,
}

impl Default for StrandOptions {
    fn default() -> Self {
        Self {
            profile: StrandProfile::Tube { sides: 4 },
            steps: 3,
            wide: Vec3::X,
        }
    }
}

fn samples(path: &[StrandPoint], steps: u32) -> Result<Vec<StrandPoint>, GeometryError> {
    if path.len() < 2
        || path
            .iter()
            .any(|p| !p.position.is_finite() || !p.radius.is_finite() || p.radius <= 0.)
        || path.windows(2).any(|w| w[0].position == w[1].position)
    {
        return Err(Invalid(
            "a strand requires distinct adjacent points with positive radii",
        ));
    }
    let mut out = Vec::with_capacity((path.len() - 1) * steps as usize + 1);
    for i in 0..path.len() - 1 {
        let a = path[i.saturating_sub(1)].position;
        let b = path[i];
        let c = path[i + 1];
        let d = path[(i + 2).min(path.len() - 1)].position;
        for j in 0..steps {
            let t = j as f32 / steps as f32;
            let f = t * t * (3. - 2. * t);
            let x = 0.5 * t * (1. - t) * (1. - t);
            let y = -0.5 * t * t * (1. - t);
            out.push(StrandPoint {
                position: b.position.lerp(c.position, f)
                    + (c.position - a) * x
                    + (d - b.position) * y,
                radius: b.radius + (c.radius - b.radius) * f,
            });
        }
    }
    out.push(path[path.len() - 1]);
    Ok(out)
}

/// Batch tapered fibers or curved ribbons into one indexed mesh. UVs run
/// across the section and along normalized arc length from root to tip.
/// Each triangle's picking label is the zero-based input path index.
///
/// ```
/// use ironshot::{geometry::{StrandPoint, strands}, glam::Vec3};
/// let guide = [
///     StrandPoint { position: Vec3::ZERO, radius: 0.02 },
///     StrandPoint { position: Vec3::Y, radius: 0.015 },
///     StrandPoint { position: Vec3::Y * 1.8 + Vec3::X * 0.2, radius: 0.002 },
/// ];
/// let fiber = strands(&[&guide], Default::default())?;
/// assert!(fiber.uvs().is_some());
/// # Ok::<(), ironshot::geometry::GeometryError>(())
/// ```
pub fn strands(paths: &[&[StrandPoint]], options: StrandOptions) -> Result<Mesh, GeometryError> {
    if paths.is_empty() || options.steps == 0 || !options.wide.is_finite() {
        return Err(Invalid(
            "strands require paths, a positive step count and a finite axis",
        ));
    }
    let cols = match options.profile {
        StrandProfile::Tube { sides } if sides >= 3 => sides.saturating_add(1),
        StrandProfile::Ribbon { columns, crown } if columns >= 2 && crown.is_finite() => columns,
        _ => {
            return Err(Invalid(
                "use at least 3 tube sides or 2 ribbon columns and a finite crown",
            ));
        }
    };
    let rows = paths.iter().fold(0usize, |sum, path| {
        sum.saturating_add(
            path.len()
                .saturating_sub(1)
                .saturating_mul(options.steps as usize),
        )
        .saturating_add(1)
    });
    check_grid(rows, cols as usize)?;
    let count = rows * cols as usize;
    let mut positions = Vec::with_capacity(count);
    let mut normals = Vec::with_capacity(count);
    let mut uvs = Vec::with_capacity(count);
    let mut faces = Vec::new();
    let mut labels = Vec::new();
    for (id, path) in paths.iter().enumerate() {
        let points = samples(path, options.steps)?;
        let length: f32 = points
            .windows(2)
            .map(|w| w[0].position.distance(w[1].position))
            .sum();
        let mut arc = 0.;
        let mut previous = None;
        let mut width = options.wide;
        for (i, p) in points.iter().enumerate() {
            let lo = points[i.saturating_sub(1)];
            let hi = points[(i + 1).min(points.len() - 1)];
            let chord = hi.position - lo.position;
            let tangent = chord
                .try_normalize()
                .ok_or(Invalid("undefined strand tangent"))?;
            if let Some(last) = previous {
                width = Quat::from_rotation_arc(last, tangent) * width;
            }
            previous = Some(tangent);
            width = (width - tangent * width.dot(tangent))
                .try_normalize()
                .unwrap_or_else(|| tangent.any_orthonormal_vector());
            let height = tangent.cross(width);
            arc += p.position.distance(lo.position);
            for j in 0..cols {
                let u = j as f32 / (cols - 1) as f32;
                let (offset, normal) = match options.profile {
                    StrandProfile::Tube { .. } => {
                        let angle = if j == cols - 1 { 0. } else { TAU * u };
                        let (s, c) = angle.sin_cos();
                        let radial = width * c + height * s;
                        let taper = (hi.radius - lo.radius) / chord.length();
                        (radial, radial - tangent * taper)
                    }
                    StrandProfile::Ribbon { crown, .. } => {
                        let x = 2. * u - 1.;
                        (
                            width * x + height * (crown * (1. - x * x)),
                            height + width * (2. * crown * x),
                        )
                    }
                };
                let k = positions.len() as u32;
                positions.push(p.position + offset * p.radius);
                normals.push(normal);
                uvs.push(Vec2::new(u, arc / length));
                if i != 0 && j != 0 {
                    let a = k - cols - 1;
                    let mut quad = [[a, a + 1, k], [a, k, k - 1]];
                    if matches!(options.profile, StrandProfile::Ribbon { .. }) {
                        for tri in &mut quad {
                            tri.swap(1, 2);
                        }
                    }
                    faces.extend(quad);
                    labels.extend([id as u32; 2]);
                }
            }
        }
    }
    Ok(Mesh::new(positions, faces)?
        .with_normals(normals)?
        .with_uvs(uvs)?
        .with_faces(labels)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fibers_and_ribbons_taper_and_hold_root_to_tip_coordinates() {
        let path = [
            StrandPoint {
                position: Vec3::ZERO,
                radius: 0.08,
            },
            StrandPoint {
                position: Vec3::Y,
                radius: 0.05,
            },
            StrandPoint {
                position: Vec3::Y * 2. + Vec3::Z * 0.3,
                radius: 0.01,
            },
        ];
        for profile in [
            StrandProfile::Tube { sides: 4 },
            StrandProfile::Ribbon {
                columns: 5,
                crown: 0.2,
            },
        ] {
            let mesh = strands(
                &[&path, &path],
                StrandOptions {
                    profile,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(mesh.positions().len(), 70);
            assert_eq!(mesh.face(47), 0);
            assert_eq!(mesh.face(48), 1);
            assert_eq!(mesh.uvs().unwrap()[0], Vec2::ZERO);
            assert_eq!(mesh.uvs().unwrap()[34], Vec2::ONE);
            assert!((mesh.positions()[34].distance(path[2].position) - 0.01).abs() < 1e-5);
            for tri in mesh.indices() {
                let [a, b, c] = tri.map(|i| mesh.positions()[i as usize]);
                let n = mesh.normals().unwrap()[tri[0] as usize];
                assert!((b - a).cross(c - a).dot(n) > 0.);
            }
        }
    }
}

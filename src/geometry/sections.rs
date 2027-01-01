use super::{GeometryError, Invalid, Mesh, Profile, TAU, Vec2, Vec3, check_grid};
use glam::Quat;

/// Topology of a loft. Closed sections omit the duplicated end vertex.
#[derive(Clone, Copy, Debug)]
pub struct LoftOptions {
    /// Wrap each section back to its first vertex.
    pub closed_u: bool,
    /// Wrap the last section back to the first one.
    pub closed_v: bool,
    /// Seal simple planar end sections with flat-shaded caps.
    pub cap: bool,
}

impl Default for LoftOptions {
    fn default() -> Self {
        Self {
            closed_u: true,
            closed_v: false,
            cap: false,
        }
    }
}

/// Interpolate between closed rings with corresponding vertices. Ends are open.
/// Wind each ring counterclockwise as seen from the far end of the loft.
pub fn loft(sections: &[&[Vec3]]) -> Result<Mesh, GeometryError> {
    loft_with(sections, LoftOptions::default())
}

/// Join equally sampled rings or strips. For a capped loft, supply planar
/// simple end polygons. Caps may be concave.
pub fn loft_with(sections: &[&[Vec3]], options: LoftOptions) -> Result<Mesh, GeometryError> {
    let rows = sections.len();
    let cols = sections.first().map_or(0, |row| row.len());
    if rows < 2 + usize::from(options.closed_v)
        || cols < 2 + usize::from(options.closed_u)
        || sections.iter().any(|s| s.len() != cols)
    {
        return Err(Invalid(
            "loft needs equally sized sections, with at least 3 samples along closed dimensions and 2 along open ones",
        ));
    }
    if options.cap && (!options.closed_u || options.closed_v) {
        return Err(Invalid(
            "only a loft of closed sections with open ends can be capped",
        ));
    }
    check_grid(rows, cols)?;
    let mut positions: Vec<Vec3> = sections.iter().flat_map(|s| s.iter().copied()).collect();
    let mut normals = vec![Vec3::ZERO; positions.len()];
    let mut faces = Vec::new();
    let index = |i: usize, j: usize| ((i % rows) * cols + j % cols) as u32;
    for i in 0..rows - usize::from(!options.closed_v) {
        for j in 0..cols - usize::from(!options.closed_u) {
            let a = index(i, j);
            let b = index(i, j + 1);
            let c = index(i + 1, j);
            let d = index(i + 1, j + 1);
            for face in [[a, b, c], [c, b, d]] {
                accumulate(&positions, &mut normals, face)?;
                faces.push(face);
            }
        }
    }
    for n in &mut normals {
        *n = n
            .try_normalize()
            .ok_or(Invalid("degenerate loft surface"))?;
    }
    if options.cap {
        for (ring, dir) in [(sections[0], -1.), (sections[rows - 1], 1.)] {
            let (n, triangles) = super::polygon::cap(ring)?;
            let base = positions.len() as u32;
            positions.extend_from_slice(ring);
            for tri in triangles {
                let [a, b, c] = tri.map(|k| k + base);
                faces.push(if dir < 0. { [c, b, a] } else { [a, b, c] });
            }
            normals.resize(positions.len(), n * dir);
        }
    }
    let mesh = Mesh::new(positions, faces)?.with_normals(normals)?;
    if options.cap || (options.closed_u && options.closed_v) {
        super::validate_solid(&mesh)?;
    }
    Ok(mesh)
}

/// A station along a smooth oval sweep. Radii are half-width and half-depth.
#[derive(Debug, Clone, Copy)]
pub struct Section {
    pub center: Vec3,
    pub radii: Vec2,
}

fn validate_path(path: &[Section]) -> Result<(), GeometryError> {
    if path.len() < 2
        || path
            .iter()
            .any(|s| !s.center.is_finite() || !s.radii.is_finite() || s.radii.min_element() <= 0.)
        || path.windows(2).any(|w| w[0].center == w[1].center)
    {
        return Err(Invalid(
            "sweep needs distinct adjacent centers, finite coordinates and positive radii",
        ));
    }
    Ok(())
}

/// Carry a simple profile along a polyline, sealing both ends.
/// The initial profile X axis is the projection of world X onto the section
/// plane, falling back to a perpendicular if travel is parallel to X.
pub fn sweep(profile: &[Vec2], path: &[Vec3]) -> Result<Mesh, GeometryError> {
    Profile::from_contours(&[profile])?.sweep(path)
}

/// Sweep any number of nested contours along a common centerline.
/// See [`Profile::sweep`] for orientation and validation.
pub fn sweep_contours(contours: &[&[Vec2]], path: &[Vec3]) -> Result<Mesh, GeometryError> {
    Profile::from_contours(contours)?.sweep(path)
}

impl Profile {
    /// Sweep this sketch including holes, islands and separate components.
    /// The origin of the sketch follows the centerline. The initial X axis
    /// is the projection of world X onto the first section plane.
    pub fn sweep(&self, path: &[Vec3]) -> Result<Mesh, GeometryError> {
        check_grid(path.len().saturating_add(2), self.points.len())?;
        let stations: Vec<_> = path
            .iter()
            .map(|&center| Section {
                center,
                radii: Vec2::ONE,
            })
            .collect();
        self.sweep_sections(&stations, Vec3::X)
    }

    /// Transport the profile along a path of stations. The two radii act
    /// as scale factors on local X and Y. The projected `wide` vector sets
    /// the initial X direction. The path must leave enough room to advance
    /// every point at every bend. Folded or self-intersecting sweeps fail.
    pub fn sweep_sections(&self, path: &[Section], mut wide: Vec3) -> Result<Mesh, GeometryError> {
        validate_path(path)?;
        if !wide.is_finite() {
            return Err(Invalid("initial sweep axis must be finite"));
        }
        let count = self.points.len();
        check_grid(path.len().saturating_add(2), count)?;
        let mut positions = Vec::with_capacity((path.len() + 2) * count);
        let mut previous = None;
        for (i, station) in path.iter().enumerate() {
            let lo = path[i.saturating_sub(1)].center;
            let hi = path[(i + 1).min(path.len() - 1)].center;
            let axis = (hi - lo)
                .try_normalize()
                .ok_or(Invalid("undefined sweep direction"))?;
            // Minimal rotation transports the frame without twist at bends.
            if let Some(old) = previous {
                wide = Quat::from_rotation_arc(old, axis) * wide;
            }
            wide = (wide - axis * wide.dot(axis))
                .try_normalize()
                .unwrap_or_else(|| axis.any_orthonormal_vector());
            let depth = axis.cross(wide);
            for &p in &self.points {
                let local = p.as_vec2() * station.radii;
                let point = station.center + wide * local.x + depth * local.y;
                if let Some(old) = previous {
                    let motion: Vec3 = point - positions[positions.len() - count];
                    if motion.dot(old) <= 0. || motion.dot(axis) <= 0. {
                        return Err(Invalid("sweep folds back through a neighboring section"));
                    }
                }
                positions.push(point);
            }
            previous = Some(axis);
        }
        let mut normals = vec![Vec3::ZERO; positions.len()];
        let mut faces = Vec::new();
        let mut labels = Vec::new();
        let stride = count as u32;
        for row in 0..path.len() - 1 {
            let base = (row * count) as u32;
            for ring in &self.rings {
                for i in ring.clone() {
                    let j = if i + 1 == ring.end { ring.start } else { i + 1 };
                    let (a, b) = (base + i as u32, base + j as u32);
                    for tri in [[a, b, a + stride], [a + stride, b, b + stride]] {
                        accumulate(&positions, &mut normals, tri)?;
                        faces.push(tri);
                        labels.push(2 + i as u32);
                    }
                }
            }
        }
        for n in &mut normals {
            *n = n.try_normalize().ok_or(Invalid("undefined sweep normal"))?;
        }
        // Both caps share a triangulation. The cutouts therefore cannot
        // be accidentally sealed by triangulating each contour separately.
        for (front, row) in [(false, 0), (true, path.len() - 1)] {
            let base = positions.len() as u32;
            positions.extend_from_within(row * count..(row + 1) * count);
            let normal = if front {
                path[row].center - path[row - 1].center
            } else {
                path[0].center - path[1].center
            }
            .normalize();
            normals.resize(positions.len(), normal);
            for &tri in &self.triangles {
                let [a, b, c] = tri.map(|i| base + i);
                let face = if front { [a, b, c] } else { [a, c, b] };
                let [p, q, r] = face.map(|i| positions[i as usize]);
                if (q - p).cross(r - p).dot(normal) <= 0. {
                    return Err(Invalid("sweep cap loses precision at this scale"));
                }
                faces.push(face);
                labels.push(u32::from(front));
            }
        }
        let mesh = Mesh::new(positions, faces)?
            .with_normals(normals)?
            .with_faces(labels)?;
        super::validate_solid(&mesh)?;
        Ok(mesh)
    }
}

// Weighting by the corner angle keeps the shading of a straight sweep
// independent of diagonal choice and neighboring edge lengths.
fn accumulate(
    positions: &[Vec3],
    normals: &mut [Vec3],
    face: [u32; 3],
) -> Result<(), GeometryError> {
    let [a, b, c] = face.map(|k| positions[k as usize]);
    let normal = (b - a)
        .cross(c - a)
        .try_normalize()
        .ok_or(Invalid("degenerate side triangle"))?;
    for (i, p, q, r) in [(face[0], a, b, c), (face[1], b, c, a), (face[2], c, a, b)] {
        let (u, v) = (q - p, r - p);
        let angle = u.cross(v).length().atan2(u.dot(v));
        normals[i as usize] += normal * angle;
    }
    Ok(())
}

/// Catmull-Rom interpolation of section centers and radii. Each pair of
/// stations spans `steps` intervals. `wide` sets the initial broad axis.
pub fn sweep_oval(
    path: &[Section],
    wide: Vec3,
    sides: u32,
    steps: u32,
) -> Result<Mesh, GeometryError> {
    validate_path(path)?;
    if sides < 3 || steps == 0 || !wide.is_finite() {
        return Err(Invalid(
            "oval sweep needs at least 3 sides, 1 step and a finite axis",
        ));
    }
    let len = (path.len() - 1)
        .saturating_mul(steps as usize)
        .saturating_add(1);
    check_grid(len, sides as usize)?;
    let profile: Vec<_> = (0..sides)
        .map(|i| Vec2::from_angle(TAU * i as f32 / sides as f32))
        .collect();
    let mut stations = Vec::with_capacity(len);
    for i in 0..path.len() - 1 {
        let a = path[i.saturating_sub(1)];
        let b = path[i];
        let c = path[i + 1];
        let d = path[(i + 2).min(path.len() - 1)];
        for j in 0..steps {
            let t = j as f32 / steps as f32;
            let u = 1. - t;
            let f = t * t * (3. - 2. * t);
            let x = 0.5 * t * u * u;
            let y = -0.5 * t * t * u;
            stations.push(Section {
                center: b.center.lerp(c.center, f)
                    + (c.center - a.center) * x
                    + (d.center - b.center) * y,
                radii: (b.radii.lerp(c.radii, f)
                    + (c.radii - a.radii) * x
                    + (d.radii - b.radii) * y)
                    .max(Vec2::splat(1e-6)),
            });
        }
    }
    stations.push(path[path.len() - 1]);
    Profile::from_contours(&[&profile])?.sweep_sections(&stations, wide)
}

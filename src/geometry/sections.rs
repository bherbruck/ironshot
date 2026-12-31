use super::{GeometryError, Invalid, Mesh, TAU, Vec2, Vec3, check_grid};
use glam::Quat;

/// Topology of a loft. Closed sections omit the duplicated end vertex.
#[derive(Clone, Copy, Debug)]
pub struct LoftOptions {
    /// Wrap each section back to its first vertex.
    pub closed_u: bool,
    /// Wrap the last section back to the first one.
    pub closed_v: bool,
    /// Seal convex end sections with flat triangle fans.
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
/// end polygons whose centroids can see every edge (convex is sufficient).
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
                let [p, q, r] = face.map(|k| positions[k as usize]);
                let n = (q - p).cross(r - p);
                for k in face {
                    normals[k as usize] += n;
                }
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
            let center = ring.iter().copied().sum::<Vec3>() / cols as f32;
            let base = positions.len() as u32;
            positions.push(center);
            positions.extend_from_slice(ring);
            let mut normal = Vec3::ZERO;
            for j in 0..cols {
                let k = (j + 1) % cols;
                let a = base + 1 + j as u32;
                let b = base + 1 + k as u32;
                normal += (ring[j] - center).cross(ring[k] - center);
                faces.push(if dir < 0. { [base, b, a] } else { [base, a, b] });
            }
            let n = normal
                .try_normalize()
                .ok_or(Invalid("degenerate loft cap"))?;
            normals.resize(positions.len(), n * dir);
        }
    }
    Ok(Mesh::new(positions, faces)?.with_normals(normals)?)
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

/// Carry a counterclockwise convex profile along a polyline, sealing both ends.
/// The initial profile X axis is the projection of world X onto the section
/// plane, falling back to a perpendicular if travel is parallel to X.
pub fn sweep(profile: &[Vec2], path: &[Vec3]) -> Result<Mesh, GeometryError> {
    if profile.len() < 3 || profile.iter().any(|p| !p.is_finite()) {
        return Err(Invalid("sweep needs at least 3 finite profile points"));
    }
    check_grid(path.len(), profile.len())?;
    let stations: Vec<_> = path
        .iter()
        .map(|&center| Section {
            center,
            radii: Vec2::ONE,
        })
        .collect();
    validate_path(&stations)?;
    sweep_sections(&stations, profile, Vec3::X)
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
    sweep_sections(&stations, &profile, wide)
}

fn sweep_sections(
    path: &[Section],
    profile: &[Vec2],
    mut wide: Vec3,
) -> Result<Mesh, GeometryError> {
    let mut rings = Vec::with_capacity(path.len() * profile.len());
    let mut previous = None;
    for (i, section) in path.iter().enumerate() {
        let lo = path[i.saturating_sub(1)].center;
        let hi = path[(i + 1).min(path.len() - 1)].center;
        let axis = (hi - lo)
            .try_normalize()
            .ok_or(Invalid("undefined sweep direction"))?;
        // Minimal rotation transports the frame without a twist at bends.
        if let Some(old) = previous {
            wide = Quat::from_rotation_arc(old, axis) * wide;
        }
        previous = Some(axis);
        wide = (wide - axis * wide.dot(axis))
            .try_normalize()
            .unwrap_or_else(|| axis.any_orthonormal_vector());
        let depth = axis.cross(wide);
        rings.extend(profile.iter().map(|&p| {
            let local = p * section.radii;
            section.center + wide * local.x + depth * local.y
        }));
    }
    let sections: Vec<_> = rings.chunks_exact(profile.len()).collect();
    loft_with(
        &sections,
        LoftOptions {
            cap: true,
            ..Default::default()
        },
    )
}

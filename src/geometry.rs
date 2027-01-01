//! Procedural, Y-up modeling. Dimensions are in scene units.
//!
//! Based on Bloodshot's mesh3d_primitives, mesh3d_ops and sweep3d.
//! Rings share vertex indices across periodic seams. Sharp creases split
//! vertices so each side can carry its own shading normal.
//!
//! This washer has a 6 mm bore, 14 mm outer diameter and 2 mm thickness.
//!
//! ```
//! use ironshot::{geometry::lathe_profile, glam::vec2};
//! let section = [
//!     vec2(3., -1.), vec2(7., -1.), vec2(7., 1.),
//!     vec2(3., 1.), vec2(3., -1.),
//! ];
//! let washer = lathe_profile(&section, 64, 35.)?;
//! assert_eq!(washer.indices().len(), 4 * 64 * 2);
//! # Ok::<(), ironshot::geometry::GeometryError>(())
//! ```

mod bevel;
mod extrusion;
mod inspection;
mod polygon;
mod refine;
mod remesh;
pub mod sdf;
mod sections;
mod strands;
mod uv;
mod validate;

pub use bevel::{BevelOptions, bevel};
pub use extrusion::{
    ExtrudeOptions, FittedExtrusion, extrude, extrude_contours, extrude_polygon,
    extrude_with_holes, rounded_rectangle,
};
pub use inspection::{
    InspectionExamples, InspectionOptions, Intersection, IntersectionKind, MeshInspection,
    ShellInfo, WallInspection, WallOptions, WallSample, inspect_mesh, inspect_mesh_with_walls,
};
pub use polygon::{Contour, Profile};
pub use refine::{Displacement, displace, displace_height, subdivide_loop};
pub use remesh::{
    RemeshOptions, RemeshStats, Remeshed, remesh, remesh_adaptive, remesh_sheet,
    remesh_sheet_adaptive, validate_sheet,
};
pub use sections::{LoftOptions, Section, loft, loft_with, sweep, sweep_contours, sweep_oval};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
pub use strands::{StrandOptions, StrandPoint, StrandProfile, strands};
pub use uv::{UnwrapOptions, UvAtlas, UvIsland, UvMethod, UvStats, unwrap_uv};
pub use validate::validate_solid;

use crate::{Mesh, MeshError};
use glam::{Vec2, Vec3, vec2, vec3};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GeometryError {
    #[error("invalid geometry: {0}")]
    Invalid(&'static str),
    #[error("tessellation exceeds the preview limit of 16,777,216 vertices")]
    TooLarge,
    #[error(transparent)]
    Mesh(#[from] MeshError),
}

use GeometryError::Invalid;

fn check_grid(rows: usize, cols: usize) -> Result<(), GeometryError> {
    // Check products before allocation, including on 32-bit targets.
    if rows.saturating_mul(cols) > 1 << 24 {
        return Err(GeometryError::TooLarge);
    }
    Ok(())
}

fn positive(values: &[f32]) -> Result<(), GeometryError> {
    if values.iter().all(|x| x.is_finite() && *x > 0.) {
        Ok(())
    } else {
        Err(Invalid("dimensions must be positive and finite"))
    }
}

/// Flat-shaded box centered at the origin. Supply the full side lengths.
pub fn cuboid(size: Vec3) -> Result<Mesh, GeometryError> {
    positive(&size.to_array())?;
    let positions = (0..8)
        .map(|i| {
            let sign = |bit| if i & bit == 0 { -0.5 } else { 0.5 };
            size * vec3(sign(1), sign(2), sign(4))
        })
        .collect();
    let mut triangles = Vec::with_capacity(12);
    for [a, b, c, d] in [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ] {
        triangles.extend([[a, b, c], [c, d, a]]);
    }
    Ok(Mesh::new(positions, triangles)?)
}

/// Capped upright cylinder with sharp rims, centered at the origin.
pub fn cylinder(radius: f32, height: f32, segments: u32) -> Result<Mesh, GeometryError> {
    positive(&[radius, height])?;
    let h = height * 0.5;
    lathe_profile(
        &[vec2(0., -h), vec2(radius, -h), vec2(radius, h), vec2(0., h)],
        segments,
        35.,
    )
}

/// Smooth sphere with one shared vertex at each pole.
pub fn sphere(radius: f32, segments: u32, rings: u32) -> Result<Mesh, GeometryError> {
    positive(&[radius])?;
    if rings < 2 || segments < 3 {
        return Err(Invalid(
            "sphere requires at least 2 latitude intervals and 3 sides",
        ));
    }
    check_grid(rings as usize, segments as usize)?;
    let mut profile = Vec::with_capacity(rings as usize + 1);
    profile.push(vec2(0., -radius));
    for i in 1..rings {
        let (s, c) = crate::math::sin_cos(PI * i as f32 / rings as f32);
        profile.push(vec2(s, -c) * radius);
    }
    profile.push(vec2(0., radius));
    lathe(&profile, segments)
}

/// Smooth ring about Y. The major radius runs to the center of the tube.
pub fn torus(major: f32, minor: f32, segments: u32, sides: u32) -> Result<Mesh, GeometryError> {
    positive(&[major, minor])?;
    if major <= minor || sides < 3 || segments < 3 {
        return Err(Invalid(
            "torus needs major > minor and at least 3 sides around each circle",
        ));
    }
    check_grid(sides as usize, segments as usize)?;
    let mut profile: Vec<_> = (0..sides)
        .map(|i| vec2(major, 0.) + Vec2::from_angle(TAU * i as f32 / sides as f32) * minor)
        .collect();
    profile.push(profile[0]);
    lathe(&profile, segments)
}

/// Revolve a smooth (radius, height) profile about Y. Walk out from the
/// bottom axis and up the exterior. To close a ring, repeat the first point.
pub fn lathe(profile: &[Vec2], segments: u32) -> Result<Mesh, GeometryError> {
    lathe_profile(profile, segments, 180.)
}

/// As [`lathe`], but preserve sharp edges at bends steeper than the
/// specified angle in degrees. A 35° threshold works well for turned parts.
pub fn lathe_profile(
    profile: &[Vec2],
    segments: u32,
    crease_degrees: f32,
) -> Result<Mesh, GeometryError> {
    if segments < 3 || !(0.0..=180.).contains(&crease_degrees) {
        return Err(Invalid(
            "lathe needs at least 3 sides and a crease angle in 0..=180",
        ));
    }
    check_grid(profile.len().saturating_mul(2), segments as usize)?;
    if profile.iter().any(|p| !p.is_finite() || p.x < 0.) {
        return Err(Invalid(
            "lathe requires finite points with nonnegative radii",
        ));
    }
    let mut path = profile.to_vec();
    path.dedup();
    let closed = path.len() > 1 && path.first() == path.last();
    if closed {
        path.pop();
    }
    let count = path.len();
    if count < if closed { 3 } else { 2 } || path.iter().all(|p| p.x == 0.) {
        return Err(Invalid("empty lathe surface"));
    }
    let circle: Vec<_> = (0..segments)
        .map(|i| {
            let (s, c) = crate::math::sin_cos(TAU * i as f32 / segments as f32);
            vec3(c, 0., -s)
        })
        .collect();
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut rings = Vec::with_capacity(count);
    let threshold = crease_degrees.to_radians().cos() - 1e-6;
    for (i, &p) in path.iter().enumerate() {
        // Clockwise perpendicular to the profile in (radius, height) space.
        let normal = |d: Vec2| vec2(d.y, -d.x).normalize_or_zero();
        let prev = path[(i + count - 1) % count];
        let next = path[(i + 1) % count];
        let a = if i > 0 || closed {
            normal(p - prev)
        } else {
            normal(next - p)
        };
        let b = if i + 1 < count || closed {
            normal(next - p)
        } else {
            a
        };
        let mut ring = |n: Vec2| {
            let start = positions.len() as u32;
            if p.x == 0. {
                positions.push(Vec3::Y * p.y);
                normals.push(if n.y > 0. { Vec3::Y } else { -Vec3::Y });
            } else {
                for &r in &circle {
                    positions.push(r * p.x + Vec3::Y * p.y);
                    normals.push(r * n.x + Vec3::Y * n.y);
                }
            }
            start
        };
        let blended = (a + b).try_normalize();
        if let Some(n) = blended.filter(|_| a.dot(b) >= threshold) {
            let start = ring(n);
            rings.push((start, start));
        } else {
            rings.push((ring(a), ring(b)));
        }
    }
    let mut faces = Vec::new();
    for i in 0..if closed { count } else { count - 1 } {
        let j = (i + 1) % count;
        let a = rings[i].1;
        let b = rings[j].0;
        let lower = path[i].x != 0.;
        let upper = path[j].x != 0.;
        for k in 0..segments {
            let next = (k + 1) % segments;
            if lower {
                faces.push([a + k, a + next, if upper { b + k } else { b }]);
            }
            if upper {
                faces.push([b + k, if lower { a + next } else { a }, b + next]);
            }
        }
    }
    Ok(Mesh::new(positions, faces)?.with_normals(normals)?)
}

/// Studio floor at Y=0 curving into a vertical wall facing +Z at Z=back.
/// The front edge must lie beyond the radius of the cove.
pub fn cyclorama(
    width: f32,
    front: f32,
    back: f32,
    radius: f32,
    height: f32,
) -> Result<Mesh, GeometryError> {
    positive(&[width, radius, height])?;
    if !front.is_finite() || !back.is_finite() || front <= back + radius || height <= radius {
        return Err(Invalid(
            "cyclorama cove must fit between the floor and wall edges",
        ));
    }
    let mut positions = Vec::with_capacity(102);
    let mut normals = Vec::with_capacity(102);
    let mut triangles = Vec::with_capacity(100);
    for i in 0..=50u32 {
        let (s, c) = match i {
            0 | 1 => (0., 1.),
            49 | 50 => (1., 0.),
            _ => (FRAC_PI_2 * (i - 1) as f32 / 48.).sin_cos(),
        };
        let y = if i == 50 { height } else { radius * (1. - c) };
        let z = if i == 0 {
            front
        } else {
            back + radius * (1. - s)
        };
        for x in [-0.5, 0.5] {
            positions.push(vec3(width * x, y, z));
            normals.push(vec3(0., c, s));
        }
        if i > 0 {
            let k = 2 * (i - 1);
            triangles.extend([[k, k + 1, k + 2], [k + 2, k + 1, k + 3]]);
        }
    }
    Ok(Mesh::new(positions, triangles)?.with_normals(normals)?)
}

#[cfg(test)]
mod tests;

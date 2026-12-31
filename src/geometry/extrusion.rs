//! Polygon tools adapted from Bloodshot's mesh3d_extrude.
use super::{FRAC_PI_2, GeometryError, Invalid, Mesh, Vec2, check_grid, positive, vec2};
use glam::DVec2;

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

fn turn(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    (b - a).perp_dot(c - a)
}

fn intersects(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> bool {
    if a.max(b).cmplt(c.min(d)).any() || c.max(d).cmplt(a.min(b)).any() {
        return false;
    }
    turn(a, b, c) * turn(a, b, d) <= 0. && turn(c, d, a) * turn(c, d, b) <= 0.
}

fn validate_polygon(points: &[DVec2]) -> Result<(), GeometryError> {
    let n = points.len();
    for i in 0..n {
        let a = points[i];
        let b = points[(i + 1) % n];
        let c = points[(i + 2) % n];
        if turn(a, b, c) == 0. && (a - b).dot(c - b) >= 0. {
            return Err(Invalid("overlapping adjacent polygon edges"));
        }
        for j in i + 2..n {
            if (j + 1) % n != i && intersects(a, b, points[j], points[(j + 1) % n]) {
                return Err(Invalid("polygon self-intersects"));
            }
        }
    }
    Ok(())
}

/// Extrude a simple XY polygon between Z = ±depth/2 with sharp edges.
/// Either winding works, and a repeated closing point is optional. Concave
/// outlines are supported. Each call takes one boundary without holes.
/// Ear clipping uses double precision to resolve narrow corners.
pub fn extrude(profile: &[Vec2], depth: f32) -> Result<Mesh, GeometryError> {
    positive(&[depth])?;
    check_grid(profile.len(), 2)?;
    let mut points: Vec<_> = profile.iter().map(|p| p.as_dvec2()).collect();
    points.dedup();
    if points.first() == points.last() {
        points.pop();
    }
    let n = points.len();
    if n < 3 || points.iter().any(|p| !p.is_finite()) {
        return Err(Invalid(
            "extrusion requires at least three finite polygon vertices",
        ));
    }
    validate_polygon(&points)?;
    let area: f64 = points[1..]
        .windows(2)
        .map(|w| turn(points[0], w[0], w[1]))
        .sum();
    if area == 0. {
        return Err(Invalid("zero-area polygon"));
    }
    if area < 0. {
        points.reverse();
    }
    let mut positions = Vec::with_capacity(n * 2);
    for z in [-0.5 * depth, 0.5 * depth] {
        positions.extend(points.iter().map(|p| p.as_vec2().extend(z)));
    }
    let mut triangles = Vec::with_capacity(4 * n - 4);
    let top = n as u32;
    for i in 0..top {
        let j = (i + 1) % top;
        triangles.extend([[i, j, j + top], [i, j + top, i + top]]);
    }
    let mut polygon: Vec<_> = (0..n).collect();
    while polygon.len() >= 3 {
        let m = polygon.len();
        let mut ear = None;
        for i in 0..m {
            let tri = [polygon[(i + m - 1) % m], polygon[i], polygon[(i + 1) % m]];
            let [a, b, c] = tri.map(|k| points[k]);
            if turn(a, b, c) <= 0. {
                continue;
            }
            // An ear cannot cut across another vertex, even on its edge.
            if polygon.iter().any(|&k| {
                let p = points[k];
                !tri.contains(&k)
                    && turn(a, b, p) >= 0.
                    && turn(b, c, p) >= 0.
                    && turn(c, a, p) >= 0.
            }) {
                continue;
            }
            let [a, b, c] = tri.map(|k| k as u32);
            triangles.extend([[c, b, a], [a + top, b + top, c + top]]);
            ear = Some(i);
            break;
        }
        polygon.remove(ear.ok_or(Invalid("polygon cannot be triangulated"))?);
    }
    Ok(Mesh::new(positions, triangles)?)
}

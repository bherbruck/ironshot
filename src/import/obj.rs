use super::{ImportError, Mesh};
use glam::{Vec2, Vec3};

/// Read Wavefront OBJ geometry. Groups share one mesh, normals belong to
/// corners, and convex n-gons are triangulated as a fan. Relative indices
/// are resolved against the tables at the point the face occurs. Texture
/// coordinates are converted to a top-left origin. Missing corners use (0,0).
pub fn obj(text: &str) -> Result<Mesh, ImportError> {
    let (mut positions, mut normals, mut texcoords) = (Vec::new(), Vec::new(), Vec::new());
    let mut uvs = Vec::new();
    let (mut points, mut shading, mut triangles) = (Vec::new(), Vec::new(), Vec::new());
    let mut smooth = false;
    for (i, line) in text.lines().enumerate() {
        let error = || ImportError::Obj(i + 1);
        let mut words = line
            .split('#')
            .next()
            .unwrap_or_default()
            .split_ascii_whitespace();
        let tag = words.next();
        let mut number = || {
            words
                .next()
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|n| n.is_finite())
                .ok_or_else(error)
        };
        match tag {
            Some("v") => positions.push(Vec3::new(number()?, number()?, number()?)),
            Some("vn") => normals.push(Vec3::new(number()?, number()?, number()?)),
            Some("vt") => {
                texcoords.push(Vec2::new(number()?, 1.0 - number()?));
            }
            Some("f") => {
                let start = points.len();
                for corner in words {
                    let mut parts = corner.split('/');
                    let p = index(parts.next().unwrap_or_default(), positions.len())
                        .ok_or_else(error)?;
                    if let Some(t) = parts.next().filter(|s| !s.is_empty()) {
                        let uv = texcoords[index(t, texcoords.len()).ok_or_else(error)?];
                        uvs.resize(points.len(), Vec2::ZERO);
                        uvs.push(uv);
                    }
                    let n = if let Some(n) = parts.next().filter(|s| !s.is_empty()) {
                        smooth = true;
                        normals[index(n, normals.len()).ok_or_else(error)?]
                    } else {
                        Vec3::ZERO
                    };
                    if parts.next().is_some() {
                        return Err(error());
                    }
                    points.push(positions[p]);
                    shading.push(n);
                }
                let end = u32::try_from(points.len()).map_err(|_| error())?;
                if points.len() - start < 3 {
                    return Err(error());
                }
                let p = points[start];
                let flat = points[start + 1..]
                    .windows(2)
                    .find_map(|v| (v[0] - p).cross(v[1] - p).try_normalize())
                    .unwrap_or(Vec3::Z);
                for n in &mut shading[start..] {
                    if *n == Vec3::ZERO {
                        *n = flat;
                    }
                }
                for j in start as u32 + 2..end {
                    triangles.push([start as u32, j - 1, j]);
                }
            }
            _ => {}
        }
    }
    let mut mesh = Mesh::new(points, triangles)?;
    if !uvs.is_empty() {
        uvs.resize(mesh.positions().len(), Vec2::ZERO);
        mesh = mesh.with_uvs(uvs)?;
    }
    if smooth {
        Ok(mesh.with_normals(shading)?)
    } else {
        Ok(mesh)
    }
}

fn index(field: &str, len: usize) -> Option<usize> {
    let raw = field.parse::<isize>().ok()?;
    let pos = if raw < 0 {
        len.checked_add_signed(raw)?
    } else {
        (raw as usize).checked_sub(1)?
    };
    (pos < len).then_some(pos)
}

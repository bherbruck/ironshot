use super::{ImportError, Mesh};
use glam::Vec3;

const INVALID: ImportError = ImportError::Invalid("malformed or truncated STL facet");

/// Decode ASCII or binary STL, preserving coordinates and winding. Normals
/// come from triangle geometry since STL normal hints can be missing.
pub fn stl(bytes: &[u8]) -> Result<Mesh, ImportError> {
    // Even binary headers may start with the word "solid".
    if let Some(raw) = bytes.get(80..84) {
        let count = u32::from_le_bytes(raw.try_into().unwrap()) as usize;
        if count.checked_mul(50) == Some(bytes.len() - 84) {
            let mut points = Vec::with_capacity(count * 3);
            for tri in bytes[84..].as_chunks::<50>().0 {
                for v in tri[12..48].as_chunks::<12>().0 {
                    let f = |i: usize| f32::from_le_bytes(v[i..i + 4].try_into().unwrap());
                    points.push(Vec3::new(f(0), f(4), f(8)));
                }
            }
            return triangles(points);
        }
    }
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let mut points = Vec::new();
    let mut open = false;
    let mut lines = text.lines().map(str::trim).filter(|s| !s.is_empty());
    while let Some(line) = lines.next() {
        let mut words = line.split_ascii_whitespace();
        match words.next() {
            Some("solid") if !open => open = true,
            Some("endsolid") if open => open = false,
            Some("facet") if open => {
                if words.next() != Some("normal") {
                    return Err(INVALID);
                }
                vector(words)?;
                if !lines
                    .next()
                    .ok_or(INVALID)?
                    .split_ascii_whitespace()
                    .eq(["outer", "loop"])
                {
                    return Err(INVALID);
                }
                for _ in 0..3 {
                    let mut vertex = lines.next().ok_or(INVALID)?.split_ascii_whitespace();
                    if vertex.next() != Some("vertex") {
                        return Err(INVALID);
                    }
                    points.push(vector(vertex)?);
                }
                if lines.next() != Some("endloop") || lines.next() != Some("endfacet") {
                    return Err(INVALID);
                }
            }
            _ => return Err(INVALID),
        }
    }
    if open {
        return Err(INVALID);
    }
    triangles(points)
}

fn vector(mut fields: std::str::SplitAsciiWhitespace<'_>) -> Result<Vec3, ImportError> {
    let mut scalar = || fields.next().and_then(|s| s.parse().ok()).ok_or(INVALID);
    let v = Vec3::new(scalar()?, scalar()?, scalar()?);
    if fields.next().is_some() || !v.is_finite() {
        return Err(INVALID);
    }
    Ok(v)
}

fn triangles(points: Vec<Vec3>) -> Result<Mesh, ImportError> {
    let count = u32::try_from(points.len()).map_err(|_| INVALID)?;
    if count == 0 {
        return Err(INVALID);
    }
    let faces = (0..count).step_by(3).map(|i| [i, i + 1, i + 2]).collect();
    Ok(Mesh::new(points, faces)?)
}

use super::{GeometryError, HashMap, InspectionOptions, Invalid, MeshInspection, Vec3};

// Cells are two radii wide to leave headroom for rounding near a boundary.
// When the quotient is huge, any *distinct* f32 coordinate is already
// farther away than the radius. Use a disjoint exact key on that axis.
fn cell(p: Vec3, radius: f64) -> [i64; 3] {
    p.to_array().map(|x| {
        let q = f64::from(x) * 0.5 / radius;
        if q.abs() >= (1u64 << 48) as f64 {
            (1i64 << 50) + i64::from(x.to_bits())
        } else {
            q.floor() as i64
        }
    })
}

pub(super) fn representatives(
    positions: &[Vec3],
    opt: InspectionOptions,
    report: &mut MeshInspection,
) -> Result<Vec<u32>, GeometryError> {
    let radius = opt.weld_tolerance;
    let mut exact = HashMap::new();
    let mut grid = HashMap::<[i64; 3], Vec<u32>>::new();
    let mut mapping = Vec::with_capacity(positions.len());
    let mut checks = 0;
    for (i, &p) in positions.iter().enumerate() {
        let bits = p.to_array().map(|x| if x == 0. { 0 } else { x.to_bits() });
        if let Some(&j) = exact.get(&bits) {
            mapping.push(j);
            continue;
        }
        let mut representative = i as u32;
        if radius > 0. {
            let key = cell(p, radius);
            let [x, y, z] = key;
            let mut best = radius * radius;
            for u in x - 1..=x + 1 {
                for v in y - 1..=y + 1 {
                    for w in z - 1..=z + 1 {
                        if let Some(bucket) = grid.get(&[u, v, w]) {
                            for &j in bucket {
                                if checks >= opt.max_pair_checks {
                                    return Err(Invalid("vertex welding budget exceeded"));
                                }
                                checks += 1;
                                let d = p
                                    .as_dvec3()
                                    .distance_squared(positions[j as usize].as_dvec3());
                                if d < best || (d == best && j < representative) {
                                    best = d;
                                    representative = j;
                                }
                            }
                        }
                    }
                }
            }
            if representative == i as u32 {
                grid.entry(key).or_default().push(representative);
            } else {
                report.max_weld_distance = report.max_weld_distance.max(best.sqrt());
            }
        }
        if representative == i as u32 {
            report.welded_vertices += 1;
        }
        exact.insert(bits, representative);
        mapping.push(representative);
    }
    Ok(mapping)
}

//! Volume-weighted tetrahedron sampling avoids rejection loops on thin solids.
use super::{DVec3, FractureError, Seeds, Source};

struct SplitMix64(u64);

impl SplitMix64 {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^= x >> 31;
        ((x >> 12) as f64 + 0.5) / (1u64 << 52) as f64
    }
}

pub(super) fn sample(source: &Source, seeds: Seeds) -> Result<Vec<DVec3>, FractureError> {
    if !(1..=4096).contains(&seeds.count) {
        return Err(FractureError::Sites);
    }
    let solid = &source.solid;
    let impact = seeds.impact.map(|p| source.local(p));
    if let Some(p) = impact
        && (!p.is_finite()
            || solid
                .faces
                .iter()
                .any(|face| face.normal.dot(p - solid.points[face.ring[0]]) > 1e-7))
    {
        return Err(FractureError::Impact);
    }
    let center = solid.center();
    let mut cumulative = Vec::with_capacity(solid.faces.len());
    let mut total = 0.;
    for face in &solid.faces {
        let [a, b, c] = [0, 1, 2].map(|i| solid.points[face.ring[i]] - center);
        total += a.dot(b.cross(c));
        cumulative.push(total);
    }
    let mut random = SplitMix64(seeds.seed);
    let mut sites = Vec::with_capacity(seeds.count);
    for _ in 0..seeds.count {
        let target = random.unit() * total;
        let index = cumulative.partition_point(|&v| v < target);
        let face = &solid.faces[index];
        let [a, b, c] = [0, 1, 2].map(|i| solid.points[face.ring[i]]);
        // Sorted uniform cuts partition the unit interval into four
        // barycentric weights uniformly distributed on a tetrahedron.
        let mut cuts = [random.unit(), random.unit(), random.unit()];
        cuts.sort_unstable_by(f64::total_cmp);
        let [x, y, z] = cuts;
        let point = center * x + a * (y - x) + b * (z - y) + c * (1. - z);
        sites.push(if let Some(focus) = impact {
            focus.lerp(point, 0.06 + 0.94 * random.unit().powi(2))
        } else {
            point
        });
    }
    Ok(sites)
}

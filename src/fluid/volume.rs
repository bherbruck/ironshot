//! Match the volume of the clipped, piecewise-linear density field before
//! meshing. No mesh allocations are needed inside the root search.
use super::{FluidError, Solver};
use crate::geometry::sdf::Grid;
use glam::Vec3;

fn tetrahedron(samples: [f32; 4]) -> f32 {
    let mut s = [0.; 4];
    let mut count = 0;
    let mut end = 4;
    for v in samples {
        if v < 0. {
            s[count] = v;
            count += 1;
        } else {
            end -= 1;
            s[end] = v;
        }
    }
    let [a, b, c, d] = s;
    let edge = |x: f32, y: f32| (x / (x - y)).clamp(0.0001, 0.9999);
    match count {
        0 => 0.,
        1 => edge(a, b) * edge(a, c) * edge(a, d),
        2 => {
            // The clipped prism decomposes into three tetrahedra.
            let (e, f, g, h) = (edge(a, c), edge(a, d), edge(b, c), edge(b, d));
            e * f + (1. - e) * g * f + (1. - f) * g * h
        }
        3 => 1. - edge(d, a) * edge(d, b) * edge(d, c),
        _ => 1.,
    }
}

fn fraction(corners: [f32; 8]) -> f32 {
    if corners.iter().all(|&v| v < 0.) {
        return 1.;
    }
    if corners.iter().all(|&v| v >= 0.) {
        return 0.;
    }
    // Match geometry::sdf's six tetrahedra around the body diagonal.
    let mut volume = 0.;
    for [a, b] in [[1, 3], [3, 2], [2, 6], [6, 4], [4, 5], [5, 1]] {
        volume += tetrahedron([corners[0], corners[a], corners[b], corners[7]]);
    }
    volume / 6.
}

pub(super) fn fit(shot: &Solver<'_>, grid: Grid, values: &mut [f32]) -> Result<(), FluidError> {
    let liquid = shot.liquid;
    let step = (grid.max - grid.min) / Vec3::from_array(grid.cells.map(|n| n as f32));
    let [nx, ny, nz] = grid.cells.map(|n| n as usize);
    let row = nx + 1;
    let plane = row * (ny + 1);
    let offsets = [
        0,
        1,
        row,
        row + 1,
        plane,
        plane + 1,
        plane + row,
        plane + row + 1,
    ];
    let mut walls = vec![f32::NEG_INFINITY; values.len()];
    let mut high = 0f32;
    for (i, &sample) in values.iter().enumerate() {
        if sample >= 0.63 {
            continue;
        }
        let p = grid.min
            + step
                * Vec3::new(
                    (i % row) as f32,
                    ((i % plane) / row) as f32,
                    (i / plane) as f32,
                );
        let mut d = (liquid.min - p).max(p - liquid.max).max_element();
        for obstacle in &liquid.obstacles {
            let distance = obstacle.distance(p);
            if !distance.is_finite() {
                return Err(FluidError::NonFinite);
            }
            d = d.max(-distance);
        }
        walls[i] = d / step.x;
        high = high.max(-sample);
    }
    let mut active = Vec::new();
    let mut low = -0.62;
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let i = z * plane + y * row + x;
                if offsets
                    .iter()
                    .any(|&j| values[i + j] + low < 0. && walls[i + j] < 0.)
                {
                    active.push(i);
                }
            }
        }
    }
    let target = shot.marker_volume() / step.as_dvec3().element_product();
    let mut offset = 0.;
    for _ in 0..16 {
        let mut total = 0.;
        for &i in &active {
            total += f64::from(fraction(
                offsets.map(|k| (values[i + k] + offset).max(walls[i + k])),
            ));
        }
        if (total - target).abs() <= target * 0.0005 {
            break;
        }
        if total > target {
            low = offset;
        } else {
            high = offset;
        }
        offset = (low + high) * 0.5;
    }
    for (v, w) in values.iter_mut().zip(walls) {
        *v = (*v + offset).max(w);
    }
    Ok(())
}

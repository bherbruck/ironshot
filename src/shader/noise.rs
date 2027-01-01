//! Three-dimensional Noise Texture with Cycles-compatible lattice gradients.
//! Integer arithmetic is modulo 2^32, including negative lattice addresses.

use glam::Vec3;

// The lookup3 finalizer (Bob Jenkins, public domain). Domain separation uses
// the number of 32-bit coordinates and the same seed for lattice and offsets.
const fn hash(x: u32, y: u32, z: u32, words: u32) -> u32 {
    const fn step(value: u32, key: u32, rotation: u32) -> u32 {
        (value ^ key).wrapping_sub(key.rotate_left(rotation))
    }
    let seed = 0xdead_beef + 4 * words + 13;
    let a = seed.wrapping_add(x);
    let b = seed.wrapping_add(y);
    let c = step(seed.wrapping_add(z), b, 14);
    let a = step(a, c, 11);
    let b = step(b, a, 25);
    let c = step(c, b, 16);
    let a = step(a, c, 4);
    let b = step(b, a, 14);
    step(c, b, 24)
}

// Decorrelate the warp and color channels with fixed, non-integral translations.
const fn shift(seed: f32) -> Vec3 {
    const fn component(seed: f32, axis: f32) -> f32 {
        let value = hash(seed.to_bits(), axis.to_bits(), 0, 2);
        100.0 + 100.0 * (value as f32 / u32::MAX as f32)
    }
    Vec3::new(
        component(seed, 0.0),
        component(seed, 1.0),
        component(seed, 2.0),
    )
}

const SHIFTS: [Vec3; 5] = [shift(0.0), shift(1.0), shift(2.0), shift(3.0), shift(4.0)];

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a * (1.0 - t) + b * t
}

fn perlin(p: Vec3) -> f32 {
    // Keep lattice addresses bounded at high octaves. Beyond a million
    // units Cycles biases each affected axis by half a cell to preserve
    // variation as single-precision coordinates lose fractional bits.
    let p = if p.abs().max_element() >= 100_000.0 {
        p.map(|x| x % 100_000.0 + if x.abs() >= 1_000_000.0 { 0.5 } else { 0.0 })
    } else {
        p
    };
    let origin = p.floor();
    let cell = origin.as_ivec3().as_uvec3();
    let f = p - origin;
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let dot = |x: u32, y: u32, z: u32| {
        let h = hash(
            cell.x.wrapping_add(x),
            cell.y.wrapping_add(y),
            cell.z.wrapping_add(z),
            3,
        ) & 15;
        let dx = f.x - x as f32;
        let dy = f.y - y as f32;
        let dz = f.z - z as f32;
        let u = if h < 8 { dx } else { dy };
        let v = match h {
            0..=3 => dy,
            12 | 14 => dx,
            _ => dz,
        };
        let a = if h & 1 == 0 { u } else { -u };
        let b = if h & 2 == 0 { v } else { -v };
        a + b
    };
    let row = |y, z| mix(dot(0, y, z), dot(1, y, z), w.x);
    let layer = |z| mix(row(0, z), row(1, z), w.y);
    0.982 * mix(layer(0), layer(1), w.z)
}

pub(super) fn noise(
    point: Vec3,
    scale: f32,
    detail: f32,
    roughness: f32,
    lacunarity: f32,
    distortion: f32,
    normalize: bool,
) -> Vec3 {
    let mut p = point * scale;
    if distortion != 0.0 {
        let delta = Vec3::new(
            perlin(p + SHIFTS[0]),
            perlin(p + SHIFTS[1]),
            perlin(p + SHIFTS[2]),
        );
        p += distortion * delta;
    }

    let detail = detail.clamp(0.0, 15.0);
    let roughness = roughness.max(0.0);
    let fbm = |q: Vec3| {
        let mut value = 0.0;
        let mut weight = 0.0;
        let mut amplitude = 1.0;
        let mut frequency = 1.0;
        for _ in 0..=detail as u32 {
            value += amplitude * perlin(q * frequency);
            weight += amplitude;
            amplitude *= roughness;
            frequency *= lacunarity;
        }
        let output = |v: f32, w: f32| if normalize { 0.5 * v / w + 0.5 } else { v };
        let base = output(value, weight);
        let t = detail.fract();
        if t == 0.0 {
            base
        } else {
            // Interpolate the two completed levels, each with its own normalization.
            let next = value + amplitude * perlin(q * frequency);
            mix(base, output(next, weight + amplitude), t)
        }
    };
    Vec3::new(fbm(p), fbm(p + SHIFTS[3]), fbm(p + SHIFTS[4]))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Blender 4.2.0 CPU Cycles, noise Color wired to a unit-strength World
    // Background. A linear offset of one was added before rendering to
    // preserve negative values, then subtracted from the 32-bit EXR.
    #[test]
    fn cycles_color_and_factor() {
        let p = Vec3::new(0.13, 0.57, -0.27);
        let ordinary = noise(p, 5.0, 2.0, 0.5, 2.0, 0.0, true);
        assert!(ordinary.abs_diff_eq(Vec3::new(0.450_188_64, 0.641_337_5, 0.574_797_5), 2e-6));
        let signed = noise(p, 0.73, 3.25, 0.72, 2.125, 0.0, false);
        assert!(signed.abs_diff_eq(Vec3::new(-0.647_667_2, 0.253_051_76, -0.630_279_5), 2e-6));
        let warped = noise(p, 1.0, 0.0, 0.5, 2.0, 1.0, true);
        assert!(warped.abs_diff_eq(Vec3::new(0.426_209_2, 0.652_411_94, 0.479_203_1), 2e-6));
    }

    #[test]
    fn cycles_large_coordinates_and_high_octaves() {
        let p = Vec3::new(-1_000_000.25, 2000.5, 1.0);
        let c = noise(p, 1.0, 15.0, 0.85, 2.0, 0.0, true);
        assert!(c.abs_diff_eq(Vec3::new(0.483_719_6, 0.497_062_68, 0.488_772_5), 2e-6));
    }

    #[test]
    fn fractional_detail_blends_normalized_levels() {
        let p = Vec3::new(-2.5, 4.0, -0.25);
        let at = |d| noise(p, 1.0, d, 0.82, 2.4, 0.0, true);
        assert!(at(1.75).abs_diff_eq(at(1.0).lerp(at(2.0), 0.75), 1e-6));
        assert_eq!(at(-2.0), at(0.0));
        assert_eq!(at(20.0), at(15.0));
        assert_eq!(noise(p, 1.0, 3.0, -1.0, 2.4, 0.0, true), at(0.0));
    }
}

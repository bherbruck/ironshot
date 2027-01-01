//! Indexed Sobol samples, adapted from linux/trace/sampling.{c,h}.
//! Adjacent paths, thread counts and frame order never change these draws.

use crate::shading::Material;
use glam::{Vec2, Vec3};
use std::f32::consts::{PI, TAU};

const AXES: usize = 96;
/// The first four dimensions belong to pixel and lens coordinates.
pub(super) const FIRST_BOUNCE: usize = 4;
const SAMPLES: usize = 1024;
const POLY: [u32; 8] = [0, 3, 7, 11, 13, 19, 25, 37];
const INIT: [&[u32]; 8] = [
    &[1],
    &[1],
    &[1, 3],
    &[1, 3, 1],
    &[1, 1, 1],
    &[1, 1, 3, 3],
    &[1, 3, 5, 13],
    &[1, 1, 5, 5, 17],
];
// Packed upper triangles of the supplementary digital net generators.
#[rustfmt::skip]
const EXTRA: [u64; AXES - 8] = [
    0x0298efa95279,0x095758304eac,0x1449758d29cc,0x1f2c4ce5ce73,
    0x0861e108191a,0x04dce6c87d62,0x0138359e1440,0x1818e71ddbdb,
    0x1d0137db651e,0x16bed855f883,0x0302aee8e132,0x04c476cd3499,
    0x18a638e3dfe2,0x1546e42b4c01,0x056ccf97f7c1,0x06cf5fb18690,
    0x17c37c90710e,0x1914978cdbe8,0x1f59eb95d35d,0x1e2249e8b897,
    0x1d36c11ef00a,0x05ecb8e7888f,0x0b1004d0f353,0x17f8fda43a8c,
    0x16210b114ed0,0x0e6462475793,0x0ae98dbfc37b,0x1ea95d2f7bce,
    0x1a64237e14c8,0x128c97efeb82,0x07acad7852f8,0x17082fccc024,
    0x04286b10bf53,0x0f9445242abb,0x1a9fefcce1d3,0x0f8f8e05ce68,
    0x0888c64fd066,0x12ab1d169d69,0x16d6328278f3,0x1144aaff469f,
    0x1dbf7b8a7850,0x17bdc76fe102,0x0586214d711c,0x0faf5f7ec854,
    0x1b729b48a1d9,0x13dbb6ea5791,0x079a958c76bc,0x1dddfb1981c4,
    0x01d3647fed6c,0x1c7eb14aceea,0x11a37ffc5c14,0x10286487bc32,
    0x1fcdf81b5019,0x1515b20425c2,0x05d5e6ce89a4,0x0ca693fa1829,
    0x149f80e4e4cf,0x0e59b9c29088,0x1dabd659f287,0x0107bfb40e7b,
    0x0d22d1aa5303,0x0225ece290de,0x1c71d80989be,0x1fd0efb2b7a7,
    0x16e05b25fa4c,0x06dcd7fc1ce9,0x037e77ca2435,0x04039b689fc7,
    0x19c6be291211,0x07868dd41019,0x1cdea03c537f,0x042a9be9b177,
    0x0be2028b3352,0x09b7c5d97e47,0x1ad70d1607fa,0x0aa108eadf62,
    0x0419ba06016e,0x0f30ec233514,0x023c807fe2af,0x09853c9c52b6,
    0x1bb607d5e9cc,0x0821ca7b0234,0x02c250dba912,0x0629c249c6eb,
    0x1ed413a542aa,0x136bdbfefa88,0x0c9ed606b535,0x1511c5e70716,
];

pub(crate) static NET: [[u16; AXES]; SAMPLES] = {
    let mut net = [[0u16; AXES]; SAMPLES];
    let mut axis = 0;
    while axis < AXES {
        let mut dirs = [0u32; 10];
        let mut j: usize = 0;
        while j < dirs.len() {
            if axis >= 8 {
                let bit = 1u32 << j;
                let column = (EXTRA[axis - 8] >> ((j * j - j) / 2)) as u32;
                dirs[j] = (bit | (column & (bit - 1))).reverse_bits();
                if j > 0 {
                    dirs[j] ^= dirs[j - 1];
                }
            } else if axis == 0 {
                dirs[j] = 1 << (31 - j);
            } else {
                let degree = INIT[axis].len();
                if j < degree {
                    dirs[j] = INIT[axis][j] << (31 - j);
                } else {
                    dirs[j] = dirs[j - degree] ^ (dirs[j - degree] >> degree);
                    let mut k = 1;
                    while k < degree {
                        if POLY[axis] & (1 << (degree - k)) != 0 {
                            dirs[j] ^= dirs[j - k];
                        }
                        k += 1;
                    }
                }
            }
            j += 1;
        }
        let mut i: usize = 1;
        while i < SAMPLES {
            net[i][axis] =
                net[i - 1][axis] ^ dirs[i.trailing_zeros() as usize].reverse_bits() as u16;
            i += 1;
        }
        axis += 1;
    }
    net
};

fn mix(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}

#[derive(Clone, Copy)]
pub(super) struct Sample {
    seed: u32,
    index: u32,
}

impl Sample {
    pub fn new(pixel: usize, seed: u32, index: u32) -> Self {
        Self {
            seed: mix((pixel as u32).wrapping_add(seed.wrapping_mul(0x9e3779b9))),
            index,
        }
    }

    pub fn draw(self, dimension: usize) -> f32 {
        let key = self.seed.wrapping_add(dimension as u32);
        let bits = if dimension >= AXES || self.index >= SAMPLES as u32 {
            mix(key.wrapping_add(self.index.wrapping_mul(0x9e3779b9)))
        } else {
            let seed = mix(key);
            let mut x = NET[self.index as usize][dimension] as u32;
            x ^= x.wrapping_mul(0x3d20adea);
            x = x.wrapping_add(seed).wrapping_mul((seed >> 16) | 1);
            x ^= x.wrapping_mul(0x05526c56);
            x ^= x.wrapping_mul(0x53a22864);
            x.reverse_bits()
        };
        ((bits >> 9) as f32 + 0.5) / 8_388_608.0
    }

    /// A separate sequence for a variable number of interior collisions.
    /// Scrambling the sequence per pixel and bounce keeps the outer camera,
    /// light and BSDF dimensions independent of the walk length.
    pub fn interior(self, dimension: usize) -> Self {
        Self {
            seed: mix(self.seed ^ (dimension as u32).wrapping_mul(0x85ebca6b)),
            index: self.index,
        }
    }

    /// Separate scrambles for coverage decisions. Variable numbers of
    /// alpha layers never shift lens, lighting or BSDF dimensions.
    pub fn opacity(self, depth: u32, layer: usize) -> f32 {
        let key = mix(depth ^ 0xac1d_07a5).wrapping_add(layer as u32);
        // Distinct high Sobol axes for the primary reservoir and early
        // continuations. Reusing an axis with another scramble can still
        // correlate half-coverage choices. Fall back to a hashed variate
        // on deep paths and long stacks, just as draw does for BSDFs.
        let axis = match (depth, layer) {
            (0, 1..=8) => AXES - layer,
            (0..=5, 0) => AXES - 9 - depth as usize,
            _ => AXES,
        };
        self.interior(key as usize).draw(axis)
    }

    pub fn pair(self, dimension: usize) -> Vec2 {
        Vec2::new(self.draw(dimension), self.draw(dimension + 1))
    }

    pub fn disk(self, dimension: usize) -> Vec2 {
        Vec2::from_angle(TAU * self.draw(dimension)) * self.draw(dimension + 1).sqrt()
    }
}

// Visible normals for anisotropic GGX from linux/trace/bsdf.c. Stretch
// the local view, warp a disk into its projected hemisphere, unstretch.
pub(super) fn visible(v: Vec3, alpha: Vec2, mut disk: Vec2) -> Vec3 {
    let scale = alpha.extend(1.0);
    let v = (v * scale).normalize();
    let tangent = Vec3::new(-v.y, v.x, 0.0).try_normalize().unwrap_or(Vec3::X);
    let c = (1.0 - disk.x * disk.x).max(0.0).sqrt();
    disk.y = c + (disk.y - c) * (0.5 + 0.5 * v.z);
    let h = tangent * disk.x
        + v.cross(tangent) * disk.y
        + v * (1.0 - disk.length_squared()).max(0.0).sqrt();
    (Vec3::new(h.x, h.y, h.z.max(0.0)) * scale).normalize()
}

fn specular_weight(mat: &Material) -> f32 {
    let diffuse = (1.0 - mat.metallic) * (1.0 - mat.transmission) * mat.albedo.max_element();
    let spec = mat.f0().max_element().max(mat.clearcoat * 0.1);
    if diffuse == 0.0 {
        1.0
    } else {
        (spec / (spec + diffuse)).clamp(0.15, 0.95)
    }
}

pub(super) fn density(mat: &Material, n: Vec3, view: Vec3, dir: Vec3) -> f32 {
    let specular = specular_weight(mat);
    specular * mat.specular_pdf(n, view, dir) + (1.0 - specular) * n.dot(dir).max(0.0) / PI
}

/// New direction, BRDF * cosine / mixture density, and that same density for MIS.
pub(super) fn scatter(
    mat: &Material,
    n: Vec3,
    view: Vec3,
    sample: Sample,
    dimension: usize,
) -> Option<(Vec3, Vec3, f32)> {
    let (x, y) = mat.basis(n);
    let v = Vec3::new(view.dot(x), view.dot(y), view.dot(n));
    if v.z <= 0.0 {
        return None;
    }
    let a = mat.slopes();
    let disk = sample.disk(dimension);
    let specular = specular_weight(mat);
    let l = if sample.draw(dimension + 2) < specular {
        (-v).reflect(visible(v, a, disk))
    } else {
        disk.extend((1.0 - disk.length_squared()).max(0.0).sqrt())
    };
    if l.z <= 0.0 {
        return None;
    }
    let dir = x * l.x + y * l.y + n * l.z;
    let pdf = density(mat, n, view, dir);
    if !pdf.is_finite() || pdf <= 0.0 {
        return None;
    }
    Some((dir, mat.brdf(n, view, dir) * (l.z / pdf), pdf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_camera_axis_matches_reference_scramble() {
        let expected = [8309231, 2518424, 1670104, 4610522, 5972786];
        for (i, bits) in expected.into_iter().enumerate() {
            let x = Sample::new(19, 912, i as u32).draw(0);
            assert_eq!(x, (bits as f32 + 0.5) / 8_388_608.0);
        }
    }

    #[test]
    fn sobol_axes_cover_each_stratum() {
        for d in 0..AXES {
            let mut seen = [false; 64];
            for i in 0..64 {
                let slot = (Sample::new(4, 7, i).draw(d) * 64.0) as usize;
                assert!(!seen[slot]);
                seen[slot] = true;
            }
        }
    }

    #[test]
    fn fallback_supports_deep_paths_and_long_exposures() {
        for d in [0, 96, 2048] {
            let x = Sample::new(usize::MAX, u32::MAX, u32::MAX).draw(d);
            assert!(x > 0.0 && x < 1.0);
        }
    }
}

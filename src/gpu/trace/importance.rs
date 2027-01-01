//! Exact solid angles per latitude row, conditional longitude distributions.
//!
//! The WGSL RNG draws 23 bits. Integer CDF endpoints let the two estimators
//! recover the same discrete probabilities even at very high contrast. A
//! minimum of one ticket per bin preserves support after quantization.
use super::GpuError;
use crate::shading::Hdri;
use std::f64::consts::PI;
use wgpu::{Device, Queue, TextureView, util::DeviceExt};

pub(super) const TICKETS: usize = 1 << 23;

#[derive(Clone)]
pub(super) struct Distribution {
    pub view: TextureView,
    pub enabled: bool,
}

pub(super) fn cdf(weights: &[f64], output: &mut [u32]) -> f64 {
    let total = weights.iter().sum::<f64>();
    if total == 0. {
        for (i, end) in output.iter_mut().enumerate() {
            *end = (((i + 1) as u64 * TICKETS as u64) / weights.len() as u64) as u32;
        }
        return 0.;
    }
    let budget = (TICKETS - weights.len()) as f64;
    let mut sum = 0.;
    for (i, (&weight, end)) in weights.iter().zip(output).enumerate() {
        sum += weight;
        *end = (sum / total * budget).round() as u32 + i as u32 + 1;
    }
    total
}

// First h elements hold the row CDF. Each following span of w words
// contains one conditional CDF. Physical texture rows are only for packing.
fn build(sky: &Hdri, table: &mut [u32]) -> bool {
    let (w, h) = sky.dimensions();
    let (w, h) = (w as usize, h as usize);
    let (rows, columns) = table.split_at_mut(h);
    let mut row_weights = Vec::with_capacity(h);
    let mut weights = vec![0.; w];
    let dtheta = PI / h as f64;
    for (y, source) in sky.pixels().chunks_exact(w).enumerate() {
        for (dst, &rgb) in weights.iter_mut().zip(source) {
            *dst = rgb.as_dvec3().dot(glam::DVec3::new(0.2126, 0.7152, 0.0722));
        }
        let flux = cdf(&weights, &mut columns[y * w..(y + 1) * w]);
        // cos(theta0)-cos(theta1) = 2 sin(midpoint) sin(dtheta/2).
        // Drop the common factors including azimuth width.
        row_weights.push(flux * ((y as f64 + 0.5) * dtheta).sin());
    }
    cdf(&row_weights, rows) > 0.
}

impl Distribution {
    pub fn new(device: &Device, queue: &Queue, sky: Option<&Hdri>) -> Result<Self, GpuError> {
        let mut enabled = false;
        let mut data = Vec::new();
        let (width, height) = if let Some(sky) = sky.filter(|d| d.strength() > 0.) {
            let (w, h) = sky.dimensions();
            let limit = device.limits().max_texture_dimension_2d;
            let count = u64::from(h) * (u64::from(w) + 1);
            if count > u64::from(limit).pow(2) || w.max(h) as usize > TICKETS {
                return Err(GpuError::Limit("HDR importance table"));
            }
            let width = w.min(limit).max(count.div_ceil(u64::from(limit)) as u32);
            let height = count.div_ceil(u64::from(width)) as u32;
            data.resize(width as usize * height as usize, 0);
            enabled = build(sky, &mut data);
            (width, height)
        } else {
            data.push(0);
            (1, 1)
        };
        // A sampled integer texture leaves all eight compute storage slots
        // available for the BVH, surface data, light sources and pixel sums.
        let texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("HDR row and longitude CDFs"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Uint,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&data),
        );
        Ok(Self {
            view: texture.create_view(&Default::default()),
            enabled,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn integer_probabilities_follow_solid_angle_and_keep_dim_texels() {
        let map = Hdri::new(2, 3, vec![Vec3::ONE; 6]).unwrap();
        let mut table = [0; 9];
        assert!(build(&map, &mut table));
        let n = TICKETS as u32;
        assert_eq!(table[2], n);
        assert!(table[0].abs_diff(n / 4) <= 1);
        assert!(table[1].abs_diff(3 * n / 4) <= 1);
        assert_eq!(&table[3..5], &[n / 2, n]);
        let mut c = [0; 3];
        cdf(&[1e20, 0., 1.], &mut c);
        assert_eq!(c, [n - 2, n - 1, n]);
    }
}

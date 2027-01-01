//! Reusable inverse sampling tables for the recovered lens.

use super::{Calibration, TrackingError, composite::sample};
use crate::{Frame, Lighting};
use glam::{Vec2, Vec3, vec2};
use rayon::{iter::Either, prelude::*};

/// Precomputed pixel-center lookup shared by all images in a shot.
/// Radial-only lenses use one quadrant. A nonzero tangential coefficient
/// requires a full lookup along the corresponding asymmetric axis.
/// Rolling-shutter correction builds a new map for each moving frame.
#[derive(Debug, Clone)]
pub struct LensMap {
    size: [u32; 2],
    extent: [usize; 2],
    samples: Vec<Vec2>,
}

impl Calibration {
    /// Turn source footage into a plate for an ideal perspective camera.
    pub fn rectification_map(self) -> Result<LensMap, TrackingError> {
        LensMap::new(self, Self::distort)
    }

    /// Warp an ideal render to match the original, distorted footage.
    pub fn distortion_map(self) -> Result<LensMap, TrackingError> {
        LensMap::new(self, Self::undistort)
    }
}

impl LensMap {
    pub(super) fn from_pixels(
        size: [u32; 2],
        inverse: impl Fn(usize, Vec2) -> Option<Vec2> + Sync,
    ) -> Self {
        let [w, h] = size.map(|n| n as usize);
        let samples = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let p = vec2((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                inverse(i, p).unwrap_or(Vec2::NAN)
            })
            .collect();
        Self {
            size,
            extent: [w, h],
            samples,
        }
    }

    fn new(
        lens: Calibration,
        inverse: fn(Calibration, Vec2) -> Option<Vec2>,
    ) -> Result<Self, TrackingError> {
        if lens.size.iter().any(|n| !(1..=8192).contains(n))
            || !lens.focal_px.is_finite()
            || lens.focal_px <= 0.
            || !lens.k1.is_finite()
            || !lens.p1.is_finite()
            || !lens.p2.is_finite()
        {
            return Err(TrackingError::InvalidSettings);
        }
        let [width, height] = lens.size.map(|n| n as usize);
        // p2 shifts both left and right towards the same side, destroying
        // reflection symmetry in X. The p1 term behaves analogously in Y.
        let w = if lens.p2 == 0. {
            width.div_ceil(2)
        } else {
            width
        };
        let h = if lens.p1 == 0. {
            height.div_ceil(2)
        } else {
            height
        };
        let samples = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let pixel = vec2((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                inverse(lens, pixel).unwrap_or(Vec2::NAN)
            })
            .collect();
        Ok(Self {
            size: lens.size,
            extent: [w, h],
            samples,
        })
    }

    /// Replace the destination with a warped copy. Filter color in linear
    /// light with premultiplied alpha. Depth and picks use the nearest sample.
    /// Out-of-bounds samples yield transparent black with no geometry.
    /// For ordinary sRGB plates, use [crate::ToneMap::Clip] and zero exposure.
    pub fn apply(
        &self,
        src: &Frame,
        dst: &mut Frame,
        lighting: &Lighting,
    ) -> Result<(), TrackingError> {
        if [src.width(), src.height()] != self.size || [dst.width(), dst.height()] != self.size {
            return Err(TrackingError::InvalidSettings);
        }
        let (w, h) = (src.width, src.height);
        let size = vec2(w as f32, h as f32);
        let [cols, rows] = self.extent;
        let linear = if dst.linear.is_empty() {
            Either::Left((0..h).into_par_iter().map(|_| None))
        } else {
            Either::Right(dst.linear.par_chunks_mut(w).map(Some))
        };
        (
            dst.rgba.par_chunks_mut(4 * w),
            dst.depth.par_chunks_mut(w),
            dst.ids.par_chunks_mut(w),
            dst.faces.par_chunks_mut(w),
            linear,
        )
            .into_par_iter()
            .enumerate()
            .for_each(|(y, (bytes, depth, ids, faces, mut linear))| {
                let row = if y >= rows { h - y - 1 } else { y } * cols;
                for x in 0..w {
                    let col = if x >= cols { w - x - 1 } else { x };
                    let mut p = self.samples[row + col];
                    if x >= cols {
                        p.x = size.x - p.x;
                    }
                    if y >= rows {
                        p.y = size.y - p.y;
                    }
                    let rgba = &mut bytes[x * 4..x * 4 + 4];
                    if !p.cmpge(Vec2::ZERO).all() || !p.cmplt(size).all() {
                        rgba.fill(0);
                        if let Some(rgb) = &mut linear {
                            rgb[x] = Vec3::ZERO;
                        }
                        depth[x] = f32::INFINITY;
                        ids[x] = 0;
                        faces[x] = 0;
                        continue;
                    }
                    let value = sample(src, p);
                    let rgb = if value.w > 0. {
                        value.truncate() / value.w
                    } else {
                        Vec3::ZERO
                    };
                    if let Some(px) = &mut linear {
                        px[x] = rgb;
                    }
                    rgba.copy_from_slice(&lighting.rgba(rgb));
                    rgba[3] = (value.w * 255.).round() as u8;
                    let j = p.y as usize * w + p.x as usize;
                    depth[x] = src.depth[j];
                    ids[x] = src.ids[j];
                    faces[x] = src.faces[j];
                }
            });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToneMap;

    #[test]
    fn tangential_warps_sample_asymmetric_coordinates_across_all_quadrants() {
        let view = Lighting {
            tone_map: ToneMap::Clip,
            ..Default::default()
        };
        let mut src = Frame::new(58, 45).unwrap();
        src.enable_linear();
        src.rgba.fill(255);
        for (i, color) in src.linear.iter_mut().enumerate() {
            let x = (i % src.width) as f32 + 0.5;
            let y = (i / src.width) as f32 + 0.5;
            *color = Vec3::new(x, y, 1.);
            src.ids[i] = (i + 1) as u32;
            src.depth[i] = i as f32 / 3000.;
        }
        let mut dst = src.clone();
        for (p1, p2, extent) in [
            (0., 0., [29, 23]),
            (0.04, 0., [29, 45]),
            (0., -0.045, [58, 23]),
            (0.04, -0.045, [58, 45]),
        ] {
            let lens = Calibration::new([58, 45], 40., -0.06).with_tangential(p1, p2);
            for (map, to_raw) in [
                (lens.rectification_map().unwrap(), false),
                (lens.distortion_map().unwrap(), true),
            ] {
                assert_eq!(map.extent, extent);
                map.apply(&src, &mut dst, &view).unwrap();
                for (i, &pixel) in dst.linear.iter().enumerate() {
                    let target = vec2((i % src.width) as f32 + 0.5, (i / src.width) as f32 + 0.5);
                    let input = if to_raw {
                        lens.undistort(target)
                    } else {
                        lens.distort(target)
                    };
                    let Some(input) =
                        input.filter(|p| p.min_element() >= 0. && p.x < 58. && p.y < 45.)
                    else {
                        assert_eq!(dst.rgba[4 * i + 3], 0);
                        assert_eq!(dst.ids[i], 0);
                        assert!(dst.depth[i].is_infinite());
                        assert_eq!(pixel, Vec3::ZERO);
                        continue;
                    };
                    let expected = input.clamp(Vec2::splat(0.5), vec2(57.5, 44.5));
                    assert!(pixel.truncate().distance(expected) < 0.00002);
                    // Nearest-texel ties can round differently after mirroring.
                    if (input - input.round()).abs().min_element() > 1e-5 {
                        let j = input.y as usize * src.width + input.x as usize;
                        assert_eq!(dst.ids[i], src.ids[j]);
                        assert_eq!(dst.depth[i], src.depth[j]);
                    }
                }
            }
        }
    }

    #[test]
    fn identity_warp_preserves_hdr_alpha_and_geometry() {
        let mut src = Frame::new(16, 18).unwrap();
        src.enable_linear();
        src.linear.fill(Vec3::new(2., 4., 8.));
        src.rgba.fill(128);
        src.ids.fill(12);
        let mut output = Frame::new(16, 18).unwrap();
        output.enable_linear();
        Calibration::new([16, 18], 13., 0.)
            .distortion_map()
            .unwrap()
            .apply(&src, &mut output, &Lighting::default())
            .unwrap();
        assert_eq!(src.linear, output.linear);
        assert_eq!(src.ids, output.ids);
        assert!(output.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 128));
    }

    #[test]
    fn lens_tables_match_pixel_projection_and_keep_picking_on_odd_frames() {
        let lens = Calibration::new([81, 59], 63., -0.32);
        let mut src = Frame::new(81, 59).unwrap();
        let mut dst = src.clone();
        for (i, p) in src.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = i % 81;
            p.copy_from_slice(&[x as u8, 128, 0, 255]);
            src.ids[i] = i as u32 + 1;
            src.faces[i] = x as u32;
            src.depth[i] = i as f32 / 5000.;
        }
        let view = Lighting {
            tone_map: ToneMap::Clip,
            ..Default::default()
        };
        let rectified = lens.rectification_map().unwrap();
        rectified.apply(&src, &mut dst, &view).unwrap();
        for (x, y) in [(0, 0), (40, 29), (71, 48), (7, 55), (80, 58)] {
            let p = lens.distort(vec2(x as f32 + 0.5, y as f32 + 0.5)).unwrap();
            let i = y * 81 + x;
            let j = p.y as usize * 81 + p.x as usize;
            assert_eq!(dst.ids[i], src.ids[j]);
            assert_eq!(dst.faces[i], src.faces[j]);
            assert_eq!(dst.depth[i], src.depth[j]);
            assert!((dst.rgba[4 * i] as f32 - (p.x - 0.5)).abs() < 1.);
        }
        let raw = lens.distortion_map().unwrap();
        raw.apply(&src, &mut dst, &view).unwrap();
        assert_eq!(dst.ids[0], 0);
        assert_eq!(dst.rgba[3], 0);
        assert!(dst.depth[0].is_infinite());
        let mut invalid = Frame::new(80, 59).unwrap();
        assert!(raw.apply(&src, &mut invalid, &view).is_err());
    }
}

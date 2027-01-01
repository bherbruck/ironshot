//! Reusable inverse sampling tables for the recovered radial lens.

use super::{Calibration, TrackingError, composite::sample};
use crate::{Frame, Lighting};
use glam::{Vec2, Vec3, vec2};
use rayon::{iter::Either, prelude::*};

/// Precomputed pixel-center lookup shared by all images in a shot.
/// Symmetry about the principal point lets us store a single quadrant.
#[derive(Debug, Clone)]
pub struct LensMap {
    size: [u32; 2],
    quadrant: Vec<Vec2>,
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
    fn new(
        lens: Calibration,
        inverse: fn(Calibration, Vec2) -> Option<Vec2>,
    ) -> Result<Self, TrackingError> {
        if lens.size.iter().any(|n| !(1..=8192).contains(n))
            || !lens.focal_px.is_finite()
            || lens.focal_px <= 0.
            || !lens.k1.is_finite()
        {
            return Err(TrackingError::InvalidSettings);
        }
        let [w, h] = lens.size.map(|n| n.div_ceil(2) as usize);
        let quadrant = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let pixel = vec2((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                inverse(lens, pixel).unwrap_or(Vec2::NAN)
            })
            .collect();
        Ok(Self {
            size: lens.size,
            quadrant,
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
        let cols = w.div_ceil(2);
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
                let row = y.min(h - y - 1) * cols;
                for x in 0..w {
                    let mut p = self.quadrant[row + x.min(w - x - 1)];
                    if x >= cols {
                        p.x = size.x - p.x;
                    }
                    if y >= h.div_ceil(2) {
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

//! Linear compositing and matte extraction. RGB in Frame stays straight
//! (unassociated), so grading does not introduce fringes at cutout edges.
use crate::{Frame, Lighting};
use glam::Vec3;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FilmError {
    #[error("enable linear RGB before rendering the layers")]
    MissingLinear,
    #[error("compositing requires matching frame dimensions")]
    Size,
}

impl Frame {
    fn check_layers(&self, other: &Self) -> Result<(), FilmError> {
        if self.width != other.width || self.height != other.height {
            return Err(FilmError::Size);
        }
        if self.linear.is_empty() || other.linear.is_empty() {
            return Err(FilmError::MissingLinear);
        }
        Ok(())
    }

    /// Make background pixels, or an arbitrary set of holdout IDs, clear.
    /// Retain geometry buffers so the original surface remains pickable.
    pub fn holdout(&mut self, remove: impl Fn(u32) -> bool) {
        for (i, &id) in self.ids.iter().enumerate() {
            if remove(id) {
                self.rgba[i * 4..i * 4 + 4].fill(0);
                if let Some(rgb) = self.linear.get_mut(i) {
                    *rgb = Vec3::ZERO;
                }
            }
        }
    }

    /// Extract neutral shadows by comparing receiver luminance with the same
    /// camera, light rig and sample sequence rendered without the subject.
    /// Bright reflections on the receiver are discarded.
    pub fn shadow_matte(&mut self, receiver: u32, clean: &Frame) -> Result<(), FilmError> {
        self.check_layers(clean)?;
        let luma = Vec3::new(0.2126, 0.7152, 0.0722);
        self.holdout(|id| id == 0);
        for (i, &id) in self.ids.iter().enumerate() {
            if id != receiver {
                continue;
            }
            let reference = clean.linear[i].dot(luma);
            let opacity = if reference > 1e-6 && clean.ids[i] == receiver {
                (1. - self.linear[i].dot(luma) / reference).clamp(0., 1.)
            } else {
                0.
            };
            self.linear[i] = Vec3::ZERO;
            self.rgba[i * 4..i * 4 + 4].copy_from_slice(&[0, 0, 0, (opacity * 255.).round() as u8]);
        }
        Ok(())
    }

    /// Place a layer over this frame using Porter-Duff source-over with
    /// straight alpha. Visible foreground pixels supply their picking data.
    pub fn composite_over(&mut self, top: &Frame, lighting: &Lighting) -> Result<(), FilmError> {
        self.check_layers(top)?;
        for (i, rgb) in self.linear.iter_mut().enumerate() {
            let a = f32::from(top.rgba[i * 4 + 3]) / 255.;
            if a == 0. {
                continue;
            }
            let dst = &mut self.rgba[i * 4..i * 4 + 4];
            let b = f32::from(dst[3]) / 255. * (1. - a);
            *rgb = (top.linear[i] * a + *rgb * b) / (a + b);
            dst.copy_from_slice(&lighting.rgba(*rgb));
            dst[3] = ((a + b) * 255.).round() as u8;
            self.ids[i] = top.ids[i];
            self.depth[i] = top.depth[i];
            self.faces[i] = top.faces[i];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Exposure;
    fn swatch(rgb: Vec3, id: u32) -> Frame {
        let mut f = Frame::new(1, 1).unwrap();
        f.enable_linear();
        f.linear[0] = rgb;
        f.ids[0] = id;
        f.rgba[3] = 255;
        f
    }
    #[test]
    fn shadow_ratio_and_linear_compositing() {
        let clean = swatch(Vec3::splat(4.), 7);
        let mut plate = swatch(Vec3::splat(1.), 7);
        plate.shadow_matte(7, &clean).unwrap();
        assert_eq!(plate.rgba, [0, 0, 0, 191]);
        let mut background = swatch(Vec3::X * 2., 9);
        background
            .composite_over(&plate, &Lighting::default())
            .unwrap();
        assert!((background.linear[0].x - 0.5).abs() < 0.01);
        assert_eq!(background.rgba[3], 255);
        assert_eq!(background.ids[0], 7);
        plate.holdout(|id| id == 7);
        assert_eq!(plate.rgba, [0; 4]);
    }

    #[test]
    fn exposure_preserves_color_at_fractional_coverage() {
        let mut out = swatch(Vec3::ZERO, 0);
        Exposure::new(&out, 2).unwrap().render(
            &mut out,
            &Lighting::default(),
            [((), 1.)].into_iter(),
            |_, f| {
                f.rgba[3] = 255;
                f.linear[0] = Vec3::X * 3.;
                f.linear[1] = Vec3::Y * 10.;
            },
        );
        assert_eq!(out.linear[0], Vec3::X * 3.);
        assert_eq!(out.rgba[3], 64);
    }
}

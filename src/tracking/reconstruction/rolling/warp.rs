use super::{RollingCamera, RollingError, Sample};
use crate::{Frame, tracking::LensMap};
use glam::{DVec3, Vec2, Vec3};

/// Geometry used to locate a point along each output ray. Translation
/// produces depth-dependent parallax. Rotation alone needs no depth.
#[derive(Clone, Copy, Debug)]
pub enum RollingSurface<'a> {
    /// Exact for pure rotations. Approximate for distant scenery.
    Infinity,
    /// A static plane in the world coordinates of the camera path.
    Plane { point: Vec3, normal: Vec3 },
    /// Row-major positive axial distances, in world units, at the **output**
    /// pixel centers. Use midpoint depths for rectification, instantaneous
    /// depths for simulation. Invalid values become transparent. These are
    /// linear distances. For Ironshot NDC depths, see
    /// [RollingCamera::rectification_from_render].
    Depth(&'a [f32]),
}

impl RollingSurface<'_> {
    fn validate(self, count: usize) -> Result<(), RollingError> {
        match self {
            Self::Infinity => Ok(()),
            Self::Plane { point, normal }
                if point.is_finite() && normal.is_finite() && normal != Vec3::ZERO =>
            {
                Ok(())
            }
            Self::Depth(depth) if depth.len() == count => Ok(()),
            _ => Err(RollingError::Surface),
        }
    }

    fn locate(self, i: usize, sample: Sample, direction: DVec3) -> Option<(DVec3, bool)> {
        let z = match self {
            Self::Infinity => return Some((direction, true)),
            Self::Depth(depth) => depth[i] as f64,
            Self::Plane { point, normal } => {
                let n = normal.as_dvec3();
                n.dot(point.as_dvec3() - sample.eye) / n.dot(direction)
            }
        };
        (z > 0. && z.is_finite()).then(|| (sample.eye + direction * z, false))
    }
}

impl RollingCamera {
    /// Correct footage at the visible surfaces of a CAD render. Render the
    /// model with [Self::midpoint] at the plate dimensions, then pass the
    /// rendered frame here. Its depth buffer supplies the exact output
    /// geometry for the warp. Pixels without geometry remain transparent.
    pub fn rectification_from_render(&self, render: &Frame) -> Result<LensMap, RollingError> {
        let lens = self.shutter.lens;
        if [render.width(), render.height()] != lens.size {
            return Err(RollingError::Surface);
        }
        let camera = self.model.at(0.);
        let near = self.camera.near as f64;
        let far = self.camera.far as f64;
        Ok(LensMap::from_pixels(lens.size, |i, p| {
            let d = render.depth()[i] as f64;
            if !(0.0..=1.0).contains(&d) {
                return None;
            }
            let z = near / ((1. - d) + d * (near / far));
            let xy = (p.as_dvec2() - self.size * 0.5) / lens.focal_px;
            let world = camera.eye + camera.rotation * (xy.extend(1.) * z);
            self.project_raw(world, false).map(|q| q.as_vec2())
        }))
    }

    /// Remove sensor skew and lens distortion in one resampling pass. The
    /// output uses the pinhole projection of [Self::midpoint]. Regenerate
    /// this table whenever the pose, motion, intrinsics or surface changes.
    pub fn rectification_map(&self, surface: RollingSurface<'_>) -> Result<LensMap, RollingError> {
        surface.validate(self.size.element_product() as usize)?;
        let camera = self.model.at(0.);
        let lens = self.shutter.lens;
        Ok(LensMap::from_pixels(lens.size, |i, p| {
            let xy = (p.as_dvec2() - self.size * 0.5) / lens.focal_px;
            let direction = camera.rotation * xy.extend(1.);
            let (world, infinite) = surface.locate(i, camera, direction)?;
            self.project_raw(world, infinite).map(|p| p.as_vec2())
        }))
    }

    /// Warp an ideal midpoint render onto the rolling-shutter source plate.
    /// No visibility reconstruction is performed at occlusion boundaries.
    pub fn distortion_map(&self, surface: RollingSurface<'_>) -> Result<LensMap, RollingError> {
        surface.validate(self.size.element_product() as usize)?;
        let lens = self.shutter.lens;
        Ok(LensMap::from_pixels(lens.size, |i, p| {
            let sample = self.model.at(self.time(p.as_dvec2()));
            let xy = self.lens.undistort(p.as_dvec2() - self.size * 0.5)?;
            let direction = sample.rotation * xy.extend(1.);
            let (world, infinite) = surface.locate(i, sample, direction)?;
            self.midpoint_pixel(world, infinite)
        }))
    }

    /// Transfer a raw tracked pixel to an undistorted midpoint pixel.
    /// Supply the point's axial distance at capture time or None for a
    /// point at infinity. Points outside the ideal crop retain their UV.
    pub fn rectify(&self, pixel: Vec2, depth: Option<f32>) -> Option<Vec2> {
        let sample = self.model.at(self.sensor_time(pixel)?);
        let xy = self.lens.undistort(pixel.as_dvec2() - self.size * 0.5)?;
        let direction = sample.rotation * xy.extend(1.);
        match depth {
            Some(z) if z > 0. && z.is_finite() => {
                self.midpoint_pixel(sample.eye + direction * z as f64, false)
            }
            Some(_) => None,
            None => self.midpoint_pixel(direction, true),
        }
    }

    fn midpoint_pixel(&self, point: DVec3, infinite: bool) -> Option<Vec2> {
        let delta = if infinite {
            point
        } else {
            point - self.model.eye
        };
        let p = self.model.rotation.conjugate() * delta;
        if p.z <= 1e-10 {
            return None;
        }
        let pixel = (self.size * 0.5 + p.truncate() * (self.shutter.lens.focal_px / p.z)).as_vec2();
        pixel.is_finite().then_some(pixel)
    }
}

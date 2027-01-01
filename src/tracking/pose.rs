//! Pose recovery from measured CAD landmarks. Film UV starts at top left.
use crate::{Camera, Projection};
use glam::{DMat3, DQuat, DVec2, DVec3, Vec2, Vec3};

/// Static point in model space and its normalized image coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Pin {
    pub point: Vec3,
    pub uv: Vec2,
}

#[derive(Clone, Copy, Debug)]
pub struct Solution {
    pub camera: Camera,
    /// RMS reprojection error in pixels, including outliers.
    pub rms: f32,
    /// Number of observations within three pixels of the fitted projection.
    pub inliers: usize,
}

#[derive(Clone, Copy)]
struct Pose {
    rotation: DQuat,
    eye: DVec3,
}

#[derive(Default)]
struct Equations {
    matrix: [[f64; 7]; 6],
    loss: f64,
    squared: f64,
    inliers: usize,
}

impl Equations {
    fn add(&mut self, p: DVec3, gradient: DVec3, delta: f64, weight: f64) {
        let r = p.cross(gradient);
        let row = [gradient.x, gradient.y, gradient.z, r.x, r.y, r.z, delta];
        for (i, eq) in self.matrix.iter_mut().enumerate() {
            for (el, b) in eq.iter_mut().zip(row) {
                *el += weight * row[i] * b;
            }
        }
    }

    // Six normal equations. Normalize each column for arbitrary CAD units.
    fn step(&self, damping: f64) -> Option<[f64; 6]> {
        let mut a = self.matrix;
        let scale: [f64; 6] = std::array::from_fn(|i| a[i][i].sqrt());
        if scale.iter().any(|x| !x.is_normal()) {
            return None;
        }
        for (i, row) in a.iter_mut().enumerate() {
            for (x, s) in row.iter_mut().zip(scale) {
                *x /= scale[i] * s;
            }
            row[6] /= scale[i];
            row[i] += damping;
        }
        for i in 0..6 {
            let pivot = (i..6).max_by(|&l, &r| a[l][i].abs().total_cmp(&a[r][i].abs()))?;
            a.swap(i, pivot);
            let d = a[i][i];
            if d.abs() < 1e-11 {
                return None;
            }
            for x in &mut a[i] {
                *x /= d;
            }
            let basis = a[i];
            for (j, row) in a.iter_mut().enumerate() {
                if i == j {
                    continue;
                }
                let factor = row[i];
                for (x, b) in row.iter_mut().zip(basis) {
                    *x -= factor * b;
                }
            }
        }
        Some(std::array::from_fn(|i| a[i][6] / scale[i]))
    }
}

/// Fit a local six-axis pose with fixed intrinsics. Start near the desired
/// pose with four or more non-collinear landmarks in front of the camera.
/// Returns None for singular geometry or if fewer than four pins agree.
pub fn solve(camera: Camera, size: [u32; 2], pins: &[Pin]) -> Option<Solution> {
    let Projection::Perspective { fov_y } = camera.projection else {
        return None;
    };
    if !camera.is_valid()
        || size.contains(&0)
        || pins.len() < 4
        || pins
            .iter()
            .any(|p| !p.uv.is_finite() || !p.point.is_finite())
    {
        return None;
    }
    let dims = DVec2::new(size[0] as f64, size[1] as f64);
    let f = 0.5 * dims.y / (0.5 * fov_y as f64).tan();
    let back = -camera.forward().as_dvec3().normalize();
    let right = camera.up.as_dvec3().cross(back).normalize();
    let mut pose = Pose {
        rotation: DQuat::from_mat3(&DMat3::from_cols(right, back.cross(right), back)).normalize(),
        eye: camera.eye.as_dvec3(),
    };
    let evaluate = |pose: Pose, radius: f64| {
        let mut eq = Equations::default();
        for pin in pins {
            let p = pose.rotation.conjugate() * (pin.point.as_dvec3() - pose.eye);
            if p.z >= -1e-12 {
                return None;
            }
            let s = -f / p.z;
            let delta = (pin.uv.as_dvec2() - 0.5) * dims - s * DVec2::new(p.x, -p.y);
            let squared = delta.length_squared();
            eq.squared += squared;
            eq.inliers += usize::from(squared <= 9.);
            // Cauchy weighting decreases the influence of mismatched tracks.
            let q = squared / radius.powi(2);
            eq.loss += q.ln_1p();
            let w = 1. / (1. + q);
            eq.add(p, s * DVec3::new(1., 0., -p.x / p.z), delta.x, w);
            eq.add(p, s * DVec3::new(0., -1., p.y / p.z), delta.y, w);
        }
        Some(eq)
    };
    for radius in [12., 2.] {
        let mut eq = evaluate(pose, radius)?;
        let mut lambda = 1e-5;
        for _ in 0..40 {
            let [x, y, z, rx, ry, rz] = eq.step(lambda)?;
            let rotation =
                (pose.rotation * DQuat::from_scaled_axis(-DVec3::new(rx, ry, rz))).normalize();
            let next = Pose {
                rotation,
                eye: pose.eye - rotation * DVec3::new(x, y, z),
            };
            if let Some(test) = evaluate(next, radius).filter(|t| t.loss < eq.loss) {
                pose = next;
                let decrease = eq.loss - test.loss;
                eq = test;
                if decrease < 1e-12 {
                    break;
                }
                lambda = (lambda * 0.25).max(1e-12);
            } else if lambda > 1e6 || eq.loss < 1e-12 {
                break;
            } else {
                lambda *= 10.;
            }
        }
    }
    let eq = evaluate(pose, 2.)?;
    eq.step(0.)?;
    let eye = pose.eye.as_vec3();
    let camera = Camera {
        eye,
        target: eye - (pose.rotation * DVec3::Z).as_vec3() * camera.eye.distance(camera.target),
        up: (pose.rotation * DVec3::Y).as_vec3(),
        ..camera
    };
    (camera.is_valid() && eq.inliers >= 4).then_some(Solution {
        camera,
        rms: (eq.squared / pins.len() as f64).sqrt() as f32,
        inliers: eq.inliers,
    })
}

/// Follow a textured 11×11 marker between two frames. A local normalized
/// correlation search tolerates exposure changes. A reverse search rejects
/// inconsistent matches. Returns normalized UV with subpixel refinement.
/// The search radius is in pixels (1..=64). Transparent patches are skipped.
pub fn track(from: &crate::Frame, to: &crate::Frame, uv: Vec2, radius: u32) -> Option<Vec2> {
    if from.width() != to.width()
        || from.height() != to.height()
        || !(1..=64).contains(&radius)
        || !uv.is_finite()
        || uv.min_element() < 0.
        || uv.max_element() > 1.
    {
        return None;
    }
    let dims = Vec2::new(from.width() as f32, from.height() as f32);
    let start = uv * dims - 0.5;
    let center = start.round().as_ivec2();
    let end = locate(from, to, center, radius as i32)?;
    let back = locate(to, from, end.round().as_ivec2(), radius as i32)?;
    if back.distance(center.as_vec2()) > 1. {
        return None;
    }
    Some((end + (start - center.as_vec2()) + 0.5) / dims)
}

fn patch(frame: &crate::Frame, at: glam::IVec2) -> Option<[f32; 121]> {
    let (x, y) = (at.x, at.y);
    if x < 5 || y < 5 || x + 5 >= frame.width() as i32 || y + 5 >= frame.height() as i32 {
        return None;
    }
    let mut p = [0.; 121];
    for (j, row) in p.as_chunks_mut::<11>().0.iter_mut().enumerate() {
        let i = 4 * ((y as usize + j - 5) * frame.width() as usize + x as usize - 5);
        for (v, rgba) in row.iter_mut().zip(frame.rgba()[i..].as_chunks::<4>().0) {
            if rgba[3] == 0 {
                return None;
            }
            *v = 0.2126 * rgba[0] as f32 + 0.7152 * rgba[1] as f32 + 0.0722 * rgba[2] as f32;
        }
    }
    let mean = p.iter().sum::<f32>() / 121.;
    for v in &mut p {
        *v -= mean;
    }
    let norm = p.iter().map(|v| v * v).sum::<f32>().sqrt();
    (norm >= 11.).then(|| p.map(|v| v / norm))
}

fn locate(from: &crate::Frame, to: &crate::Frame, p: glam::IVec2, r: i32) -> Option<Vec2> {
    use glam::IVec2;
    let reference = patch(from, p)?;
    let score = |q| patch(to, q).map(|b| reference.iter().zip(b).map(|(x, y)| x * y).sum::<f32>());
    let mut best = (p, 0.8);
    let mut runner = -1.;
    for dy in -r..=r {
        for dx in -r..=r {
            let q = p + IVec2::new(dx, dy);
            if let Some(s) = score(q) {
                if s > best.1 {
                    runner = best.1;
                    best = (q, s);
                } else if s > runner {
                    runner = s;
                }
            }
        }
    }
    if best.1 - runner < 0.0001 || best.1 <= 0.8 {
        return None;
    }
    let offset = |axis| {
        let (Some(l), Some(h)) = (score(best.0 - axis), score(best.0 + axis)) else {
            return 0.;
        };
        let d = 2. * best.1 - l - h;
        if d > 1e-5 && best.1 >= l && best.1 >= h {
            0.5 * (h - l) / d
        } else {
            0.
        }
    };
    Some(best.0.as_vec2() + Vec2::new(offset(IVec2::X), offset(IVec2::Y)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recover_pose_despite_one_mistracked_point() {
        let camera = Camera::default();
        let target = camera.orbit(0.14, -0.08).pan(Vec3::new(0.12, 0.02, -0.03));
        let rays = target.rays(16. / 9.);
        let mut pins = Vec::new();
        for x in [-1., 1.] {
            for y in [-1., 1.] {
                for z in [-1., 1.] {
                    let point = Vec3::new(x, y, z);
                    pins.push(Pin {
                        point,
                        uv: rays.project(point).unwrap().uv,
                    });
                }
            }
        }
        let solution = solve(camera, [1920, 1080], &pins).unwrap();
        assert!(solution.rms < 0.001);
        pins[3].uv += Vec2::splat(0.2);
        let solution = solve(camera, [1920, 1080], &pins).unwrap();
        assert_eq!(solution.inliers, 7);
        assert!(solution.camera.eye.distance(target.eye) < 0.002);
        assert!(solution.camera.forward().distance(target.forward()) < 0.001);
    }

    #[test]
    fn marker_follows_motion_and_rejects_blanks() {
        use crate::Frame;
        let image = |shift: usize, gain: u8| {
            let mut frame = Frame::new(64, 64).unwrap();
            for y in 0..64 {
                for x in 0..64 {
                    let a = (x + 64 - shift) % 64;
                    let v = ((a * 43 + y * 23 + a * y * 17) % 119) as u8 * gain;
                    let i = 4 * (y * 64 + x);
                    frame.rgba[i..i + 4].copy_from_slice(&[v, v, v, 255]);
                }
            }
            frame
        };
        let start = Vec2::splat(0.5);
        let original = image(0, 1);
        let result = track(&original, &image(7, 2), start, 10).unwrap();
        assert!(((result - start) * 64. - Vec2::new(7., 0.)).length() < 0.1);
        assert_eq!(track(&original, &image(0, 0), start, 10), None);
        assert_eq!(track(&original, &original, Vec2::ZERO, 10), None);
    }

    #[test]
    fn singular_tracks_are_rejected() {
        let pin = Pin {
            point: Vec3::ZERO,
            uv: Vec2::splat(0.5),
        };
        assert!(solve(Camera::default(), [800, 600], &[pin; 5]).is_none());
        assert!(solve(Camera::default(), [800, 600], &[pin; 3]).is_none());
    }
}

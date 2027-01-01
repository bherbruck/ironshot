//! Point and spot emitters following KHR_lights_punctual.
use super::{DirectionalLight, radiance_valid};
use glam::Vec3;

/// World-space cone around the direction of travel, with half-angles in radians.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub direction: Vec3,
    pub inner: f32,
    pub outer: f32,
}

/// A delta-position emitter. Intensity is linear RGB per steradian.
/// Distances are measured in scene units. No range means inverse-square falloff.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PunctualLight {
    pub position: Vec3,
    pub intensity: Vec3,
    pub range: Option<f32>,
    pub spot: Option<Spot>,
}

impl PunctualLight {
    pub fn point(position: Vec3, intensity: Vec3) -> Self {
        Self {
            position,
            intensity,
            range: None,
            spot: None,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.position.is_finite()
            && radiance_valid(self.intensity)
            && self.range.is_none_or(|r| r.is_finite() && r > 0.)
            && self.spot.is_none_or(|s| {
                s.direction.is_normalized()
                    && s.inner >= 0.
                    && s.inner < s.outer
                    && s.outer <= std::f32::consts::FRAC_PI_2
            })
    }

    /// Incident light and distance for a visibility ray. Returns no sample
    /// at the singularity, outside the cone or beyond the range.
    pub fn sample(&self, position: Vec3) -> Option<(DirectionalLight, f32)> {
        let delta = self.position - position;
        let r2 = delta.length_squared();
        if r2 <= 1e-20 || !r2.is_finite() {
            return None;
        }
        let distance = r2.sqrt();
        let direction = delta / distance;
        let mut weight = 1. / r2;
        if let Some(range) = self.range {
            if distance >= range {
                return None;
            }
            weight *= 1. - (distance / range).powi(4);
        }
        if let Some(spot) = self.spot {
            let outer = crate::math::cos(spot.outer);
            let spread = (crate::math::cos(spot.inner) - outer).max(f32::EPSILON);
            let t = ((-direction.dot(spot.direction) - outer) / spread).clamp(0., 1.);
            weight *= t * t;
        }
        let radiance = self.intensity * weight;
        (weight > 0. && radiance.is_finite()).then_some((
            DirectionalLight {
                direction,
                radiance,
            },
            distance,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inverse_square_and_cutoff() {
        let mut l = PunctualLight::point(Vec3::ZERO, Vec3::splat(8.));
        assert_eq!(l.sample(Vec3::ZERO), None);
        assert_eq!(
            l.sample(-2. * Vec3::Y),
            Some((DirectionalLight::new(Vec3::Y, Vec3::splat(2.)), 2.))
        );
        l.range = Some(4.);
        assert!(l.sample(4. * Vec3::Y).is_none());
        assert_eq!(
            l.sample(2. * Vec3::Y).unwrap().0.radiance,
            Vec3::splat(1.875)
        );
        l.range = Some(f32::NAN);
        assert!(!l.is_valid());
    }
    #[test]
    fn cone_falloff_is_quadratic_in_cosine() {
        let mut l = PunctualLight::point(Vec3::ZERO, Vec3::ONE);
        let mut spot = Spot {
            direction: Vec3::Z,
            inner: 0.,
            outer: std::f32::consts::FRAC_PI_3,
        };
        l.spot = Some(spot);
        assert!(l.is_valid());
        assert_eq!(l.sample(Vec3::Z).unwrap().0.radiance, Vec3::ONE);
        assert!(l.sample(Vec3::X).is_none());
        let middle = Vec3::new(7f32.sqrt() / 4., 0., 0.75);
        assert!((l.sample(middle).unwrap().0.radiance.x - 0.25).abs() < 1e-5);
        spot.inner = spot.outer;
        l.spot = Some(spot);
        assert!(!l.is_valid());
    }
}

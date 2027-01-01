use std::f32::consts::PI;

use glam::{Vec2, Vec3};

/// A uniformly emitting rectangular card. The edges are full world-space
/// vectors, so `u.cross(v)` points out of the working side. Skewed cards
/// are also supported.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaLight {
    pub center: Vec3,
    pub u: Vec3,
    pub v: Vec3,
    /// Scene-linear radiance per emitting side.
    pub radiance: Vec3,
    pub two_sided: bool,
}

impl AreaLight {
    /// Create a one-sided light with a fixed radiance.
    pub fn new(center: Vec3, u: Vec3, v: Vec3, radiance: Vec3) -> Self {
        Self {
            center,
            u,
            v,
            radiance,
            two_sided: false,
        }
    }

    /// Convert total working-side flux to Lambertian radiance. This lets a
    /// softbox change size without changing the light's total power.
    pub fn from_flux(center: Vec3, u: Vec3, v: Vec3, flux: Vec3) -> Self {
        Self::new(center, u, v, flux / (PI * u.cross(v).length()))
    }

    pub fn is_valid(&self) -> bool {
        let area = self.area();
        self.center.is_finite()
            && area > 0.0
            && area.is_finite()
            && self.radiance.is_finite()
            && self.radiance.min_element() >= 0.0
    }

    pub fn area(&self) -> f32 {
        self.u.cross(self.v).length()
    }

    pub fn normal(&self) -> Vec3 {
        self.u.cross(self.v).normalize_or_zero()
    }

    /// Map the unit square onto the card.
    pub fn point(&self, uv: Vec2) -> Vec3 {
        self.center + (uv.x - 0.5) * self.u + (uv.y - 0.5) * self.v
    }

    fn density(&self, distance: f32, projected_area: f32) -> Option<f32> {
        let area = if self.two_sided {
            projected_area.abs()
        } else {
            projected_area
        };
        let pdf = distance * distance / area;
        (pdf.is_finite() && pdf > 0.0).then_some(pdf)
    }

    /// Sample uniformly in area from two uniform numbers in the unit square.
    /// Returns direction toward the light, distance, radiance and probability
    /// density per steradian. The back of a one-sided card emits no light.
    pub fn sample(&self, origin: Vec3, uv: Vec2) -> Option<(Vec3, f32, Vec3, f32)> {
        let delta = self.point(uv) - origin;
        let distance = delta.length();
        let direction = delta / distance;
        let pdf = self.density(distance, self.u.cross(self.v).dot(-direction))?;
        Some((direction, distance, self.radiance, pdf))
    }

    /// Distance and solid-angle density for a unit ray reaching an emitting
    /// side. Both sampling strategies use the same area-to-angle conversion.
    pub fn intersect(&self, origin: Vec3, direction: Vec3) -> Option<(f32, f32)> {
        let area = self.u.cross(self.v);
        let projected = area.dot(-direction);
        let distance = (origin - self.center).dot(area) / projected;
        if distance <= 0.0 {
            return None;
        }
        let pdf = self.density(distance, projected)?;
        let offset = origin - self.center + direction * distance;
        // Solve for the two edge coefficients without assuming perpendicular edges.
        let limit = area.length_squared() * 0.5;
        let inside = offset.cross(self.v).dot(area).abs() <= limit
            && self.u.cross(offset).dot(area).abs() <= limit;
        inside.then_some((distance, pdf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flux_is_per_side_and_one_sided_cards_reject_back_hits() {
        let mut light = AreaLight::from_flux(
            Vec3::ZERO,
            Vec3::X * 3.0,
            Vec3::Y * 4.0,
            Vec3::splat(PI * 12.0),
        );
        let uv = Vec2::splat(0.5);
        assert!(light.is_valid());
        assert_eq!(light.radiance, Vec3::ONE);
        assert_eq!(light.intersect(Vec3::Z * 6.0, -Vec3::Z), Some((6.0, 3.0)));
        assert_eq!(light.intersect(-Vec3::Z, Vec3::Z), None);
        assert_eq!(light.sample(-Vec3::Z, uv), None);
        light.two_sided = true;
        assert!(light.sample(-Vec3::Z, uv).is_some());
        assert_eq!(light.intersect(Vec3::ZERO, Vec3::Z), None);
        assert_eq!(light.intersect(Vec3::Z, Vec3::X), None);
        assert_eq!(light.intersect(Vec3::Z, Vec3::Z), None);
        light.u = light.v;
        assert!(!light.is_valid());
    }

    #[test]
    fn light_samples_and_ray_intersections_agree_for_skewed_cards() {
        let light = AreaLight::new(Vec3::X, Vec3::X * 2.0, Vec3::X + Vec3::Y, Vec3::ONE);
        let origin = Vec3::new(-0.4, 0.5, 2.0);
        for uv in [Vec2::new(0.1, 0.5), Vec2::new(0.9, 0.75)] {
            let (dir, distance, _, pdf) = light.sample(origin, uv).unwrap();
            let (hit, density) = light.intersect(origin, dir).unwrap();
            assert!((distance - hit).abs() < 1e-5);
            assert!((pdf - density).abs() < 1e-5);
        }
        let outside = light.point(Vec2::new(1.1, 0.5));
        assert_eq!(
            light.intersect(origin, (outside - origin).normalize()),
            None
        );
    }
}

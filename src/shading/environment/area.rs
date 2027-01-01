use std::f32::consts::{FRAC_1_PI, FRAC_PI_2, FRAC_PI_4, PI};

use glam::{Vec2, Vec3};

/// Aperture inside the parallelogram spanned by the light's two vectors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AreaShape {
    #[default]
    Rectangle,
    Ellipse,
}

impl AreaShape {
    fn fraction(self) -> f32 {
        match self {
            Self::Rectangle => 1.,
            Self::Ellipse => FRAC_PI_4,
        }
    }
}

/// Radius and azimuthal unit vector of a uniform concentric disk sample.
fn concentric(uv: Vec2) -> (f32, Vec2) {
    let p = uv * 2. - 1.;
    if p == Vec2::ZERO {
        return (0., Vec2::X);
    }
    let (r, angle) = if p.x.abs() > p.y.abs() {
        (p.x, FRAC_PI_4 * (p.y / p.x))
    } else {
        (p.y, FRAC_PI_2 - FRAC_PI_4 * (p.x / p.y))
    };
    let (sin, cos) = angle.sin_cos();
    (r.abs(), r.signum() * Vec2::new(cos, sin))
}

/// Invert F(s) = 3s² - 2s³. Exact square edges would land on the
/// zero-density rim, and small x loses precision in 1 - 2x.
fn cone_radius(x: f32) -> f32 {
    let x = x.min(1_f32.next_down());
    if x < 1e-4 {
        (x / 3.).sqrt() + x / 9.
    } else {
        0.5 - ((1. - 2. * x).asin() / 3.).sin()
    }
}

struct Footprint {
    normal: Vec3,
    height: f32,
    radius: f32,
    cot: f32,
    peak: f32,
}

impl Footprint {
    /// The area density is 3(1-s)/(πR²). Convert to steradians with
    /// distance²/cosine, cancelling the squared plane distance first.
    fn density(&self, s: f32, cosine: f32) -> Option<f32> {
        let amplitude = (3. * self.cot * self.cot).min(f32::MAX);
        let pdf = amplitude * FRAC_1_PI * (1. - s) / (cosine * cosine * cosine);
        (pdf.is_finite() && pdf > 0.).then_some(pdf)
    }
}

/// An emitting card with full edge vectors (ellipse diameters) in world
/// space. The vectors may be skewed. Their cross product points out of
/// the working side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaLight {
    pub center: Vec3,
    pub u: Vec3,
    pub v: Vec3,
    /// Scene-linear radiance per emitting side at full spread.
    pub radiance: Vec3,
    pub two_sided: bool,
    pub shape: AreaShape,
    /// Full emission angle in radians, in `(0, PI]`. Narrower spreads
    /// concentrate the same radiant flux around the normal.
    pub spread: f32,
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
            shape: AreaShape::Rectangle,
            spread: PI,
        }
    }

    /// Convert total working-side flux to Lambertian radiance. This lets a
    /// softbox change size without changing the light's total power.
    pub fn from_flux(center: Vec3, u: Vec3, v: Vec3, flux: Vec3) -> Self {
        Self::new(center, u, v, flux / (PI * u.cross(v).length()))
    }

    /// Elliptical light with full diameter vectors `u` and `v`.
    pub fn ellipse(center: Vec3, u: Vec3, v: Vec3, radiance: Vec3) -> Self {
        Self {
            shape: AreaShape::Ellipse,
            ..Self::new(center, u, v, radiance)
        }
    }

    /// Elliptical light with the specified radiant flux per emitting side.
    pub fn ellipse_from_flux(center: Vec3, u: Vec3, v: Vec3, flux: Vec3) -> Self {
        let mut light = Self::ellipse(center, u, v, flux);
        light.radiance /= PI * light.area();
        light
    }

    #[must_use]
    pub fn with_spread(mut self, radians: f32) -> Self {
        self.spread = radians;
        self
    }

    pub fn is_valid(&self) -> bool {
        let area = self.area();
        self.center.is_finite()
            && area > 0.0
            && area.is_finite()
            && self.radiance.is_finite()
            && self.radiance.min_element() >= 0.0
            && self.spread > 0.
            && self.spread <= PI
            && (self.radiance.max_element() * self.spread_coefficients().1).is_finite()
    }

    pub fn area(&self) -> f32 {
        self.u.cross(self.v).length() * self.shape.fraction()
    }

    pub fn normal(&self) -> Vec3 {
        self.u.cross(self.v).normalize_or_zero()
    }

    /// Uniform area map. Concentric rings keep the square's center at the
    /// center of the ellipse and preserve symmetry for preview quadrature.
    pub fn point(&self, uv: Vec2) -> Vec3 {
        let p = match self.shape {
            AreaShape::Rectangle => uv - 0.5,
            AreaShape::Ellipse => {
                let (r, radial) = concentric(uv);
                radial * (0.5 * r)
            }
        };
        self.center + p.x * self.u + p.y * self.v
    }

    /// Returns `(cotangent, peak)` for evaluating the normalized angular
    /// profile as `peak * max(0, 1 - cotangent * tan(angle))`.
    pub fn spread_coefficients(&self) -> (f32, f32) {
        if self.spread == PI {
            return (0., 1.);
        }
        let half = f64::from(self.spread) * 0.5;
        let cot = half.tan().recip();
        // 1 - half * cot(half) loses all significant digits near zero.
        let integral = if half < 0.1 {
            let x = half * half;
            x * (1. / 3. + x * (1. / 45. + x * (2. / 945. + x / 4725.)))
        } else {
            1. - half * cot
        };
        (
            (cot as f32).min(f32::MAX),
            (integral.recip() as f32).min(f32::MAX),
        )
    }

    #[inline]
    fn gain(&self, tangent: f32) -> f32 {
        let (cot, peak) = self.spread_coefficients();
        peak * (1. - cot * tangent).max(0.)
    }

    /// Radiance multiplier for a cosine relative to an emitting normal.
    pub fn spread_gain(&self, cosine: f32) -> f32 {
        if cosine <= 0. {
            return 0.;
        }
        if self.spread == PI {
            return 1.;
        }
        let c = cosine.min(1.);
        self.gain(((1. - c) * (1. + c)).sqrt() / c)
    }

    /// Radiance leaving the card along a world-space direction.
    pub fn emission(&self, direction: Vec3) -> Vec3 {
        let normal = self.normal();
        let cosine = normal.dot(direction);
        if cosine == 0. || (cosine < 0. && !self.two_sided) {
            return Vec3::ZERO;
        }
        if self.spread == PI {
            return self.radiance;
        }
        // Measuring the sine directly also resolves narrow cones where a
        // unit direction's dot product has already rounded to one.
        let tangent = normal.cross(direction).length() / cosine.abs();
        self.radiance * self.gain(tangent)
    }

    fn density(&self, distance: f32, projected_area: f32) -> Option<f32> {
        let area = if self.two_sided {
            projected_area.abs()
        } else {
            projected_area
        };
        let pdf = distance * distance / (area * self.shape.fraction());
        (pdf.is_finite() && pdf > 0.0).then_some(pdf)
    }

    /// Sample uniformly in area from two uniform numbers in the unit square.
    /// Returns direction toward the light, distance, radiance and probability
    /// density per steradian. Points beyond the spread have zero radiance
    /// but retain their geometric PDF.
    pub fn sample(&self, origin: Vec3, uv: Vec2) -> Option<(Vec3, f32, Vec3, f32)> {
        let delta = self.point(uv) - origin;
        let distance = delta.length();
        let direction = delta / distance;
        let pdf = self.density(distance, self.u.cross(self.v).dot(-direction))?;
        let radiance = if self.spread == PI {
            self.radiance
        } else {
            self.emission(-direction)
        };
        Some((direction, distance, radiance, pdf))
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
        self.contains(offset, area).then_some((distance, pdf))
    }

    fn contains(&self, offset: Vec3, area: Vec3) -> bool {
        // Solve for the two edge coefficients without assuming perpendicular edges.
        let coords = Vec2::new(
            offset.cross(self.v).dot(area),
            self.u.cross(offset).dot(area),
        );
        let limit = area.length_squared() * 0.5;
        match self.shape {
            AreaShape::Rectangle => coords.abs().max_element() <= limit,
            AreaShape::Ellipse => (coords / limit).length_squared() <= 1. + 8. * f32::EPSILON,
        }
    }

    fn footprint(&self, origin: Vec3) -> Option<Footprint> {
        if self.spread == PI {
            return None;
        }
        let (cot, peak) = self.spread_coefficients();
        let normal = self.normal();
        let height = (origin - self.center).dot(normal);
        let radius = height.abs() / cot;
        (PI * radius * radius < self.area()).then_some(Footprint {
            normal,
            height,
            radius,
            cot,
            peak,
        })
    }

    /// Sample a direction toward the card, concentrating samples in the
    /// angular emission footprint when it is smaller than the aperture.
    /// Out-of-aperture draws are null samples, with no resampling or PDF
    /// renormalization. Pair with [Self::intersect_towards] for MIS.
    pub fn sample_towards(&self, origin: Vec3, uv: Vec2) -> Option<(Vec3, f32, Vec3, f32)> {
        let Some(disk) = self.footprint(origin) else {
            return self.sample(origin, uv);
        };
        if disk.height == 0. || (disk.height < 0. && !self.two_sided) {
            return None;
        }
        let (r, azimuth) = concentric(uv);
        let s = cone_radius(r * r);
        let axis = self.u.normalize();
        let radial = axis * azimuth.x + disk.normal.cross(axis) * azimuth.y;
        let foot = (origin - self.center) - disk.normal * disk.height;
        if !self.contains(foot + radial * (disk.radius * s), self.u.cross(self.v)) {
            return None;
        }
        // Building the ray in the local cone basis preserves tiny angles
        // even when adding the sample offset to a world position would lose it.
        let slope = s / disk.cot;
        let cosine = (1. + slope * slope).sqrt().recip();
        let direction = (radial * slope - disk.normal * disk.height.signum()) * cosine;
        let distance = disk.height.abs() / cosine;
        let pdf = disk.density(s, cosine)?;
        let radiance = self.radiance * (disk.peak * (1. - s));
        Some((direction, distance, radiance, pdf))
    }

    /// Intersect a unit ray and return the density used by [Self::sample_towards].
    pub fn intersect_towards(&self, origin: Vec3, direction: Vec3) -> Option<(f32, f32)> {
        let Some(disk) = self.footprint(origin) else {
            return self.intersect(origin, direction);
        };
        let along = disk.normal.dot(-direction);
        if along == 0. || (along < 0. && !self.two_sided) {
            return None;
        }
        let distance = disk.height / along;
        if distance <= 0. || !distance.is_finite() {
            return None;
        }
        let cosine = along.abs();
        let s = disk.normal.cross(direction).length() * disk.cot / cosine;
        let pdf = disk.density(s, cosine)?;
        let offset = origin - self.center + direction * distance;
        self.contains(offset, self.u.cross(self.v))
            .then_some((distance, pdf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_samples_match_the_mis_density_on_tilted_skewed_cards() {
        let mut light = AreaLight::new(
            Vec3::new(0.3, -0.1, 0.75),
            Vec3::new(2., 1., 0.5),
            Vec3::new(-0.3, 3., 0.8),
            Vec3::ONE,
        )
        .with_spread(0.3);
        let back = light.center - light.normal();
        assert!(light.sample_towards(back, Vec2::splat(0.5)).is_none());
        assert!(light.intersect_towards(back, light.normal()).is_none());
        light.two_sided = true;
        for shape in [AreaShape::Rectangle, AreaShape::Ellipse] {
            light.shape = shape;
            for side in [-1., 1.] {
                let origin = light.center + light.normal() * (side * 2.);
                for uv in [
                    Vec2::splat(0.5),
                    Vec2::new(0.05, 0.33),
                    Vec2::new(0.59, 0.79),
                ] {
                    let (dir, d, emitted, pdf) = light.sample_towards(origin, uv).unwrap();
                    let (hit, inverse) = light.intersect_towards(origin, dir).unwrap();
                    assert!((d - hit).abs() < 1e-5);
                    assert!((inverse / pdf - 1.).abs() < 2e-5);
                    assert!((emitted.x / light.emission(-dir).x - 1.).abs() < 2e-5);
                }
            }
        }
    }

    #[test]
    fn clipped_draws_do_not_change_the_density_of_accepted_samples() {
        let light = AreaLight::new(Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::ONE).with_spread(0.2);
        let edge = Vec3::Z + 0.5 * Vec3::X;
        let inside = Vec2::new(0.25, 0.5);
        let outside = Vec2::new(0.75, 0.5);
        let sample = light.sample_towards(edge, inside).unwrap();
        assert_eq!(light.sample_towards(Vec3::Z, inside), Some(sample));
        assert!(light.intersect_towards(edge, sample.0).is_some());
        assert!(light.sample_towards(edge, outside).is_none());
        let missed = light.sample_towards(Vec3::Z, outside).unwrap().0;
        assert!(light.intersect_towards(edge, missed).is_none());

        // At this distance the full card is a smaller proposal.
        let far = 10. * Vec3::Z;
        let draw = light.sample(far, inside).unwrap();
        assert_eq!(light.sample_towards(far, inside), Some(draw));
        assert_eq!(
            light.intersect_towards(far, draw.0),
            light.intersect(far, draw.0)
        );
        let off_axis = light.sample(Vec3::Z, inside).unwrap().0;
        assert!(light.intersect(Vec3::Z, off_axis).is_some());
        assert!(light.intersect_towards(Vec3::Z, off_axis).is_none());
    }

    #[test]
    fn focused_distribution_integrates_to_full_diffuse_irradiance() {
        let light =
            AreaLight::ellipse(Vec3::ZERO, 8. * Vec3::X, 8. * Vec3::Y, Vec3::ONE).with_spread(1.2);
        // The entire disk is visible. The integrand is radially symmetric,
        // so stratifying the cumulative mass along one radius suffices.
        let mut irradiance = 0_f64;
        for i in 0..4096 {
            let x = (i as f32 + 0.5) / 4096.;
            let uv = Vec2::new(0.5 + 0.5 * x.sqrt(), 0.5);
            let (dir, _, emitted, pdf) = light.sample_towards(2. * Vec3::Z, uv).unwrap();
            let s = dir.x / (-dir.z * 0.6_f32.tan());
            assert!((s * s * (3. - 2. * s) - x).abs() < 1e-6);
            irradiance += f64::from(-dir.z * emitted.x / pdf);
        }
        assert!((irradiance / 4096. - std::f64::consts::PI).abs() < 2e-5);
    }

    #[test]
    fn tiny_footprints_retain_energy_and_direction_far_from_world_origin() {
        let center = Vec3::new(1e6, -1e6, 0.);
        let origin = center + Vec3::Z;
        for spread in [1e-4, 1e-8, 1e-14] {
            let light = AreaLight::new(center, Vec3::X, Vec3::Y, Vec3::ONE).with_spread(spread);
            for uv in [
                Vec2::ZERO,
                Vec2::ONE,
                Vec2::splat(0.5),
                Vec2::new(0.75, 0.5),
            ] {
                let (dir, _, emitted, pdf) = light.sample_towards(origin, uv).unwrap();
                assert!(emitted.x.is_finite() && emitted.x > 0.);
                assert!((-dir.z * emitted.x / pdf - PI).abs() < 1e-5);
                if uv != Vec2::splat(0.5) {
                    assert!(dir.truncate().length() > 0.);
                }
                let (_, inverse) = light.intersect_towards(origin, dir).unwrap();
                assert!((inverse / pdf - 1.).abs() < 0.003);
            }
        }
    }

    #[test]
    fn skewed_ellipse_uses_full_diameters_and_matches_the_ray_pdf() {
        let u = 4. * Vec3::X;
        let v = Vec3::X + 2. * Vec3::Y;
        let center = Vec3::new(0.7, 0.3, -3.);
        let card = AreaLight::ellipse_from_flux(center, u, v, Vec3::splat(2. * PI * PI));
        assert_eq!(card.shape, AreaShape::Ellipse);
        assert_eq!(card.area(), 2. * PI);
        assert!(card.radiance.abs_diff_eq(Vec3::ONE, 1e-6));
        assert_eq!(card.point(Vec2::splat(0.5)), center);
        let origin = center + 3. * Vec3::Z;
        let (_, pdf) = card.intersect(origin, -Vec3::Z).unwrap();
        assert!((pdf - 9. / (2. * PI)).abs() < 1e-6);
        for uv in [Vec2::new(0.23, 0.68), Vec2::new(0.81, 0.39), Vec2::ONE] {
            let (direction, distance, _, pdf) = card.sample(origin, uv).unwrap();
            let (hit, density) = card.intersect(origin, direction).unwrap();
            assert!((distance - hit).abs() < 1e-5);
            assert!((pdf - density).abs() < 1e-5);
        }
        // Inside the bounding rectangle, outside the ellipse.
        let corner = center + 0.4 * (u + v);
        assert!(
            card.intersect(origin, (corner - origin).normalize())
                .is_none()
        );
        assert_eq!(card.sample(center - Vec3::Z, Vec2::ZERO), None);
    }

    #[test]
    fn ellipse_samples_are_uniform_in_area() {
        let disk = AreaLight::ellipse(Vec3::ZERO, 2. * Vec3::X, 2. * Vec3::Y, Vec3::ONE);
        let mut mean = Vec3::ZERO;
        let mut second = Vec3::ZERO;
        for i in 0..64 {
            for j in 0..64 {
                let uv = (Vec2::new(i as f32, j as f32) + 0.5) / 64.;
                let p = disk.point(uv);
                assert!(p.length_squared() <= 1.);
                mean += p;
                second += p * p;
            }
        }
        assert!((mean / 4096.).length() < 1e-6);
        assert!((second / 4096.).abs_diff_eq(Vec3::new(0.25, 0.25, 0.), 0.0002));
    }

    #[test]
    fn spread_preserves_hemispherical_flux_per_side() {
        let base = AreaLight::new(Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::ONE);
        assert_eq!(base.shape, AreaShape::Rectangle);
        assert_eq!(base.spread_coefficients(), (0., 1.));
        for angle in [0., -1., PI + 0.01, f32::INFINITY, f32::NAN] {
            assert!(!base.with_spread(angle).is_valid());
        }
        for spread in [PI, FRAC_PI_2, 0.45, 0.02] {
            let light = base.with_spread(spread);
            assert!(light.is_valid());
            // Integrate gain * cos(theta) d(omega) / PI on the emitting cone.
            let step = spread * 0.5 / 4096.;
            let mut flux = 0.;
            for i in 0..4096 {
                let theta = (i as f32 + 0.5) * step;
                let (s, c) = theta.sin_cos();
                let power = light.emission(Vec3::new(s, 0., c)).x;
                flux += 2. * power * s * c * step;
            }
            assert!((flux - 1.).abs() < 2e-5, "spread={spread}, flux={flux}");
        }
    }

    #[test]
    fn angular_falloff_is_shared_by_direct_samples_and_emitter_hits() {
        let mut light =
            AreaLight::ellipse(Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::ONE).with_spread(FRAC_PI_2);
        let center = Vec2::splat(0.5);
        let (dir, _, emitted, pdf) = light.sample(Vec3::Z + 0.5 * Vec3::X, center).unwrap();
        assert_eq!(emitted, light.emission(-dir));
        assert!((emitted.x - light.spread_gain(-dir.z)).abs() < 1e-5);
        assert!((emitted.x - 0.5 / (1. - FRAC_PI_4)).abs() < 1e-5);
        assert!(pdf > 0.);
        assert_eq!(light.emission(-Vec3::Z), Vec3::ZERO);
        let (_, _, outside, pdf) = light.sample(Vec3::Z + 2. * Vec3::X, center).unwrap();
        assert_eq!(outside, Vec3::ZERO);
        assert!(pdf > 0.);
        light.two_sided = true;
        assert_eq!(light.emission(dir), emitted);
        let narrow = light.with_spread(1e-5);
        assert!((narrow.spread_gain(1.) / 1.2e11 - 1.).abs() < 1e-6);
        // These directions round to the same cosine at single precision.
        let half = narrow.emission(Vec3::new(2.5e-6, 0., 1.)).x;
        assert!((half / narrow.spread_gain(1.) - 0.5).abs() < 1e-6);
        assert_eq!(narrow.emission(Vec3::new(6e-6, 0., 1.)), Vec3::ZERO);
    }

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

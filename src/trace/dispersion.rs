//! Continuous wavelength sampling for RGB scenes. Overlapping triangular
//! response curves approximate three broad sensor bands. Each integrates
//! to one after normalization, so a flat spectrum stays neutral.

use super::{
    CameraSegment, PreparedScene, Sample,
    passes::{LightPass, LightSource, PixelLayers, Recorder},
};
use crate::Material;
use glam::Vec3;

const PEAKS: Vec3 = Vec3::new(625.0, 545.0, 465.0);
const WIDTH: f32 = 80.0;

// Invert a triangular density centered on the chosen response peak.
fn wavelength(channel: usize, u: f32) -> f32 {
    let x = 2.0 * u - 1.0;
    let offset = (1.0 - (1.0 - x.abs()).sqrt()).copysign(x);
    PEAKS[channel] + WIDTH * offset
}

// Draw independently of lens, light selection and scattering dimensions.
fn draw(sample: Sample) -> f32 {
    sample.interior(0xc3e7_68b9).draw(77)
}

fn enabled(material: &Material) -> bool {
    material.abbe > 0.0 && material.base_ior > 1.0
}

pub(super) struct Band {
    channel: usize,
    wavelength: Option<f32>,
}

impl Band {
    pub(super) fn new(channel: usize) -> Self {
        Self {
            channel,
            wavelength: None,
        }
    }

    /// Keep one wavelength throughout the nested medium stack.
    pub fn tune(&mut self, material: &mut Material, sample: Sample) {
        if enabled(material) {
            let nm = *self
                .wavelength
                .get_or_insert_with(|| wavelength(self.channel, draw(sample)));
            material.base_ior = material.ior_at(nm);
        }
    }
}

impl PreparedScene<'_> {
    pub(super) fn path(
        &self,
        segment: CameraSegment,
        coverage: f32,
        sample: Sample,
        mut lighting: Option<&mut PixelLayers<'_>>,
    ) -> (Vec3, f32) {
        let mut color = Vec3::ZERO;
        let mut opacity = coverage;
        if coverage > 0. {
            color = self.component(segment, coverage, sample, lighting.as_deref_mut());
        }
        if coverage < 1. {
            // A hole in the surface coverage can expose a longer path
            // through the same volume. Use a distinct weighted trace for
            // that branch, retaining the same camera sample.
            let uncovered = 1. - coverage;
            if !self.volumes.is_empty() {
                color += self.component(
                    CameraSegment {
                        next: None,
                        ..segment
                    },
                    uncovered,
                    sample,
                    lighting,
                );
                if self.transparent {
                    let t = self.grid_transmission(&segment.ray, segment.near, segment.far, true);
                    opacity =
                        1. - uncovered * t.dot(Vec3::new(0.2126, 0.7152, 0.0722)).clamp(0., 1.);
                }
            } else if !self.transparent {
                let backdrop = self.scene.lighting.background * uncovered;
                color += backdrop;
                if let Some(pixel) = lighting {
                    let mut record = Recorder::new(pixel);
                    record.primary(LightPass::Environment, backdrop);
                    record.source(LightSource::Background, backdrop);
                    record.commit(pixel);
                }
            }
        }
        (color, opacity)
    }

    fn component(
        &self,
        mut segment: CameraSegment,
        coverage: f32,
        sample: Sample,
        mut lighting: Option<&mut PixelLayers<'_>>,
    ) -> Vec3 {
        // A camera inside refractive glass already participates in the
        // solid's free-flight process. Keep the competing clocks there.
        if self.volumes.is_empty()
            || segment.next.is_some_and(|h| {
                let material = &self.scene.instances[h.instance].material;
                !h.front_face && material.transmission > 0.
            })
        {
            return self.spectral_path(segment, coverage, sample, lighting);
        }
        let (through, collision) = self.camera_flights(&segment, sample);
        segment.flight = Some(through);
        let mut result = self.spectral_path(segment, coverage, sample, lighting.as_deref_mut());
        if let Some(event) = collision {
            segment.flight = Some(event);
            result += self.spectral_path(segment, coverage, sample, lighting);
        }
        result
    }

    fn spectral_path(
        &self,
        segment: CameraSegment,
        coverage: f32,
        sample: Sample,
        lighting: Option<&mut PixelLayers<'_>>,
    ) -> Vec3 {
        // The first path is a normal RGB path until it meets dispersive
        // glass. Replay only affected paths, keeping random choices common
        // across channels so noise does not create artificial color fringes.
        let mut red = Band::new(0);
        let mut passes = lighting.as_deref().map(Recorder::new);
        let mut rgb = self.trace_band(segment, sample, &mut red, None, passes.as_mut());
        if red.wavelength.is_some() {
            for channel in 1..3 {
                let mut other = lighting.as_deref().map(Recorder::new);
                let color = self.trace_band(
                    segment,
                    sample,
                    &mut Band::new(channel),
                    None,
                    other.as_mut(),
                );
                rgb[channel] = color[channel];
                if let (Some(dst), Some(src)) = (&mut passes, other) {
                    dst.take_channel(&src, channel);
                }
            }
        }
        if coverage < 1.0 {
            rgb *= coverage;
            if let Some(src) = &mut passes {
                src.scale(coverage);
            }
        }
        if let (Some(dst), Some(src)) = (lighting, passes) {
            src.commit(dst);
        }
        rgb
    }
}

/// The forward pass has a fixed photon budget. Draw one wavelength
/// from the equal mixture of all three bands and weight each channel
/// by its response divided by that mixture density.
fn photon_spectrum(u: f32) -> (f32, Vec3) {
    let v = 3.0 * u;
    // Multiplication can round a draw to an exact band boundary.
    let nm = wavelength((v as usize).min(2), v.fract().clamp(1e-6, 1.0 - 1e-6));
    let response = (Vec3::ONE - (PEAKS - Vec3::splat(nm)).abs() / WIDTH).max(Vec3::ZERO);
    let sum = response.element_sum();
    (nm, response * (3.0 / sum))
}

#[derive(Default)]
pub(super) struct PhotonSpectrum(Option<f32>);

impl PhotonSpectrum {
    pub fn tune(&mut self, material: &mut Material, flux: &mut Vec3, sample: Sample) {
        if enabled(material) {
            let nm = *self.0.get_or_insert_with(|| {
                let (nm, response) = photon_spectrum(draw(sample));
                *flux *= response;
                nm
            });
            material.base_ior = material.ior_at(nm);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, Frame, Instance, Mesh, PathTracer, Projection, Scene, geometry};
    use glam::{Mat4, vec3};

    #[test]
    fn abbe_number_reproduces_fraunhofer_indices_and_rejects_invalid_glass() {
        let mut glass = Material {
            base_ior: 1.62,
            abbe: 36.0,
            ..Material::glass()
        };
        assert!(glass.is_valid());
        let f = glass.ior_at(486.1);
        let d = glass.ior_at(587.6);
        let c = glass.ior_at(656.3);
        assert!(f > d && d > c);
        assert!((glass.base_ior - d).abs() < 1e-6);
        assert!(((d - 1.0) / (f - c) - glass.abbe).abs() < 0.001);
        for invalid in [-1.0, f32::NAN, f32::INFINITY, 0.1] {
            glass.abbe = invalid;
            assert!(!glass.is_valid());
        }
        glass.abbe = 0.0;
        assert_eq!(glass.ior_at(410.0), glass.base_ior);
        glass.abbe = 20.0;
        glass.base_ior = 1.0;
        assert_eq!(glass.ior_at(410.0), 1.0);
    }

    #[test]
    fn spectral_photons_conserve_white_flux_with_matching_band_centroids() {
        let mut flux = Vec3::ZERO;
        let mut center = Vec3::ZERO;
        let count = 12_288;
        for i in 0..count {
            let (nm, weight) = photon_spectrum(i as f32 / count as f32);
            assert!(weight.is_finite() && weight.min_element() >= 0.0);
            flux += weight;
            center += weight * nm;
        }
        assert!((flux / count as f32).abs_diff_eq(Vec3::ONE, 0.001));
        assert!((center / flux).abs_diff_eq(PEAKS, 0.1));
    }

    #[test]
    fn wavelength_is_preserved_across_nested_dielectrics() {
        let mut media = super::super::dielectric::Media::default();
        let mut band = Band::new(2);
        let mut outer = Material {
            abbe: 56.0,
            ..Material::glass()
        };
        band.tune(&mut outer, Sample::new(14, 17, 0));
        let nm = band.wavelength.unwrap();
        media.enter(&outer);
        let mut inner = Material {
            abbe: 24.0,
            base_ior: 1.72,
            ..Material::glass()
        };
        let expected = outer.base_ior / inner.ior_at(nm);
        band.tune(&mut inner, Sample::new(5, 40, 0));
        assert_eq!(media.eta(&inner, true), expected);
        media.enter(&inner);
        assert!((media.eta(&inner, false) * expected - 1.0).abs() < 1e-6);
    }

    // A 30 degree wedge viewed head-on. A white slit lies behind the
    // prism, centered at the ray predicted by Snell's law for the d line.
    fn slit(abbe: f32, ior: f32) -> Frame {
        let mut scene = Scene::default();
        scene.lighting.lights.clear();
        scene.lighting.ambient = Vec3::ZERO;
        scene.lighting.background = Vec3::ZERO;
        let angle = 30_f32.to_radians();
        let shape = geometry::cuboid(vec3(2.0, 1.5, 1.6)).unwrap();
        let mut points = shape.positions().to_vec();
        for p in &mut points {
            if p.z < 0.0 {
                p.z += angle.tan() * p.x;
            }
        }
        let prism = Mesh::new(points, shape.indices().to_vec()).unwrap();
        scene.push(Instance::new(
            prism,
            Material {
                abbe,
                base_ior: ior,
                roughness: 0.0,
                ..Material::glass()
            },
        ));
        let deviation = (ior * angle.sin()).asin() - angle;
        let slit = geometry::cuboid(vec3(0.04, 2.0, 0.001)).unwrap();
        let white = Material {
            emission: Vec3::ONE,
            ..Default::default()
        };
        scene.push(
            Instance::new(slit, white).with_transform(Mat4::from_translation(vec3(
                -7.0 * deviation.tan(),
                0.0,
                -7.8,
            ))),
        );
        let mut frame = Frame::new(160, 1).unwrap();
        frame.enable_linear();
        let camera = Camera {
            eye: 3.0 * Vec3::Z,
            target: Vec3::ZERO,
            projection: Projection::Orthographic { height: 0.01 },
            ..Default::default()
        };
        PathTracer {
            samples: 128,
            bounces: 2,
            seed: 107,
        }
        .render(&scene, &camera, &mut frame);
        frame
    }

    #[test]
    fn prism_renders_a_resolved_spectrum_only_for_dispersive_glass() {
        let centroid = |frame: &Frame| {
            let mut sum = Vec3::ZERO;
            let mut position = Vec3::ZERO;
            for (x, &rgb) in frame.linear.iter().enumerate() {
                sum += rgb;
                position += x as f32 * rgb;
            }
            assert!(sum.min_element() > 2.0, "{sum:?}");
            position / sum
        };
        let control = slit(0.0, 1.6);
        let white = centroid(&control);
        assert!(white.abs_diff_eq(Vec3::splat(79.5), 0.35), "{white:?}");
        assert_eq!(white.x, white.z);
        let dispersive = slit(24.0, 1.6);
        let color = centroid(&dispersive);
        assert!(
            color.z > color.y + 8.0 && color.y > color.x + 5.0,
            "{color:?}"
        );
        assert_eq!(dispersive.ids, control.ids);
        assert_eq!(dispersive.depth, control.depth);
        assert_eq!(slit(24.0, 1.0).linear, slit(0.0, 1.0).linear);
    }
}

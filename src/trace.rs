//! CPU path tracing with indexed Sobol sampling and reusable acceleration.
//!
//! [PathTracer::prepare] shares a scene across camera views. For animation
//! that moves parts, use [PathTracer::prepare_cached] with a persistent [Bvh].
//! All sample accumulation takes place before exposure and tone mapping.
//!
//! The path tracer combines anisotropic GGX sampling with direct samples
//! of rectangular and elliptical lights, HDR environments and two-sided
//! emissive meshes. [AreaLight::spread](crate::shading::AreaLight::spread)
//! controls the emission angle on both direct and indirect paths.
//! Emissive triangles block other lights and cast shadows. Analytic cards
//! are visible in reflections and do not block other sources. Camera misses
//! use the backdrop unless [PreparedScene::with_transparent_background]
//! is set. [AlphaMode](crate::AlphaMode) controls surface coverage for
//! camera, shadow and secondary rays independently of glass transmission.
//! Even zero-bounce renders sample direct mesh lighting.
//! At volume collisions, explicit samples of embedded mesh and area
//! lights are combined with phase-function samples.
//!
//! For glass with uniform interior media use closed, consistently wound shells.
//! Set [Material::transmission](crate::Material::transmission) to one,
//! define absorption and scattering in inverse scene units, and increase
//! [PathTracer::bounces] to cover every crossed interface and volume event.
//! The medium stack assumes nested solids. It does not resolve overlapping
//! boundaries. Use [PreparedScene::with_caustics] to focus directional,
//! point, spot, area and mesh lights through glass onto opaque surfaces.
//! A positive [Material::abbe](crate::Material::abbe) enables Cauchy
//! dispersion in both camera and photon paths. Each affected camera path
//! samples one wavelength per RGB band, reusing its lens and BSDF draws.
//! For scenes dominated by indirect light, [PreparedScene::with_guiding]
//! learns per-cell directional distributions in a separate training pass.
//!
//! For opaque wax or resin set [Material::subsurface](crate::Material::subsurface)
//! and [Material::scattering](crate::Material::scattering) above zero on a
//! closed, outward-wound mesh. The CPU tracer then transports diffuse light
//! between distinct surface points. Each interior walk is one outer shading
//! event, independent of the configured number of indirect bounces.
//! Attach a [crate::hair::Fiber] to a swept strand instance with
//! [PreparedScene::with_fiber] to replace its surface scattering.
//! Add overlapping [VolumeGrid]s with [PreparedScene::with_volume] for
//! participating media independent of surface geometry.
//! For layered opaque finishes with thin film and fuzz see
//! [OpenPbr] and [PreparedScene::with_openpbr].

mod bvh;
mod caustics;
mod dielectric;
mod dispersion;
mod emitters;
pub(crate) mod fiber;
mod guiding;
pub(crate) mod openpbr;
pub mod passes;
mod sampling;
mod subsurface;
mod transport;
mod volume;
pub use volume::{Phase, VolumeError, VolumeGrid, VolumeMedium, Voxel};

use crate::{Camera, Frame, Scene};
use bvh::Ray;
pub use bvh::{Bvh, BvhStats};
pub use caustics::Caustics;
use emitters::Emitters;
use glam::{Vec2, Vec3, Vec4};
pub use guiding::Guiding;
pub use openpbr::{OpenPbr, OpenPbrBsdf, OpenPbrError, OpenPbrResponse, OpenPbrSample, ThinFilm};
use rayon::{iter::Either, prelude::*};
#[cfg(feature = "gpu")]
pub(crate) use sampling::NET;
use sampling::Sample;
use std::{borrow::Cow, ops::Range};

/// Render a fixed number of paths, or a maximum when using adaptive sampling.
#[derive(Debug, Clone, Copy)]
pub struct PathTracer {
    /// Paths per pixel. Zero is treated as one.
    pub samples: u32,
    /// Number of scattering events following the primary surface.
    /// Zero uses direct lighting and a filtered studio approximation.
    pub bounces: u32,
    /// Change to decorrelate noise across repeated exposures.
    pub seed: u32,
}

impl Default for PathTracer {
    fn default() -> Self {
        Self {
            samples: 8,
            bounces: 2,
            seed: 0,
        }
    }
}

/// Stop sampling a pixel once every linear RGB channel and, for transparent
/// films, the alpha channel have a sufficiently small standard error.
/// This variance estimate is a convergence heuristic
/// for stratified samples, not a statistical confidence guarantee.
#[derive(Clone, Copy, Debug)]
pub struct AdaptiveSampling {
    /// First convergence check, clamped to at least two samples.
    pub min_samples: u32,
    /// Error budget proportional to each channel's running mean.
    pub relative_error: f32,
    /// Additional tolerance in scene-linear radiance, including near black.
    pub absolute_error: f32,
}

impl Default for AdaptiveSampling {
    fn default() -> Self {
        Self {
            min_samples: 8,
            relative_error: 0.03,
            absolute_error: 0.001,
        }
    }
}

#[derive(Default)]
struct Moments {
    mean: Vec4,
    m2: Vec4,
}

impl Moments {
    fn converged(&mut self, sample: Vec4, count: u32, options: AdaptiveSampling) -> bool {
        let n = count as f32;
        let delta = sample - self.mean;
        self.mean += delta / n;
        self.m2 += delta * (sample - self.mean);
        if count < options.min_samples.max(2) {
            return false;
        }
        let tolerance = self.mean.abs() * options.relative_error.max(0.0)
            + Vec4::splat(options.absolute_error.max(0.0));
        self.m2.cmple(tolerance * tolerance * (n * (n - 1.0))).all()
    }
}

impl PathTracer {
    /// Index a validated scene once. The borrow prevents stale geometry.
    pub fn prepare<'s>(&self, scene: &'s Scene) -> PreparedScene<'s> {
        PreparedScene {
            scene,
            bvh: Cow::Owned(Bvh::new(scene)),
            emitters: Emitters::new(scene),
            caustics: None,
            guide: None,
            fibers: Vec::new(),
            openpbr: Vec::new(),
            volumes: Vec::new(),
            transparent: false,
            settings: *self,
        }
    }

    /// Refresh the acceleration structure while retaining unchanged mesh data.
    pub fn prepare_cached<'s>(&self, scene: &'s Scene, bvh: &'s mut Bvh) -> PreparedScene<'s> {
        bvh.update(scene);
        PreparedScene {
            scene,
            bvh: Cow::Borrowed(bvh),
            emitters: Emitters::new(scene),
            caustics: None,
            guide: None,
            fibers: Vec::new(),
            openpbr: Vec::new(),
            volumes: Vec::new(),
            transparent: false,
            settings: *self,
        }
    }

    /// Render a validated scene and camera into all frame buffers.
    pub fn render(&mut self, scene: &Scene, camera: &Camera, frame: &mut Frame) {
        self.prepare(scene).render(camera, frame)
    }

    /// Return the total number of paths traced across the entire image.
    pub fn render_adaptive(
        &self,
        scene: &Scene,
        camera: &Camera,
        frame: &mut Frame,
        adaptive: AdaptiveSampling,
    ) -> u64 {
        self.prepare(scene).render_adaptive(camera, frame, adaptive)
    }
}

/// A static scene and reusable acceleration structure.
pub struct PreparedScene<'s> {
    scene: &'s Scene,
    bvh: Cow<'s, Bvh>,
    emitters: Emitters,
    caustics: Option<Box<caustics::PhotonMap>>,
    guide: Option<Box<guiding::Guide>>,
    fibers: Vec<fiber::Binding>,
    openpbr: Vec<openpbr::Binding>,
    volumes: Vec<VolumeGrid>,
    transparent: bool,
    settings: PathTracer,
}

/// Clip planes apply only to the primary segment, including its grids.
#[derive(Clone, Copy)]
struct CameraSegment {
    ray: Ray,
    next: Option<bvh::Hit>,
    near: f32,
    far: f32,
    flight: Option<volume::Flight>,
}

/// Progressive accumulation tied to a fixed scene, camera and output size.
pub struct Progressive<'a, 's> {
    prepared: &'a PreparedScene<'s>,
    camera: Camera,
    width: usize,
    sums: Vec<Vec4>,
    count: u32,
}

impl Progressive<'_, '_> {
    /// Accumulate up to `samples` additional paths per pixel and return the
    /// cumulative count. Batch boundaries leave sample order unchanged.
    ///
    /// # Panics
    /// The frame must have the original dimensions.
    pub fn advance(&mut self, frame: &mut Frame, samples: u32) -> u32 {
        assert_eq!(
            (frame.width, frame.ids.len()),
            (self.width, self.sums.len())
        );
        let end = self
            .count
            .saturating_add(samples)
            .min(self.prepared.settings.samples.max(1));
        if end > self.count {
            self.prepared.integrate(
                &self.camera,
                frame,
                self.count..end,
                None,
                Some(&mut self.sums),
                None,
            );
            self.count = end;
        }
        self.count
    }
}

impl<'s> PreparedScene<'s> {
    /// Make primary camera misses transparent. The RGB planes remain
    /// straight (unassociated), including partial surface coverage and
    /// antialiased edges. Reflections and indirect lighting are unchanged.
    #[must_use]
    pub fn with_transparent_background(mut self) -> Self {
        self.transparent = true;
        self
    }

    /// Start an independent, initially empty accumulation for this view.
    pub fn progressive(&self, camera: &Camera, frame: &Frame) -> Progressive<'_, 's> {
        Progressive {
            prepared: self,
            camera: *camera,
            width: frame.width,
            sums: vec![Vec4::ZERO; frame.ids.len()],
            count: 0,
        }
    }

    /// Render a camera view. IDs and depths always come from the center ray
    /// through the pinhole, even when depth of field is enabled.
    pub fn render(&self, camera: &Camera, frame: &mut Frame) {
        self.integrate(
            camera,
            frame,
            0..self.settings.samples.max(1),
            None,
            None,
            None,
        );
    }

    /// Render until each pixel meets the error budget or exhausts its samples.
    /// Returns the total number of paths traced.
    pub fn render_adaptive(
        &self,
        camera: &Camera,
        frame: &mut Frame,
        adaptive: AdaptiveSampling,
    ) -> u64 {
        self.integrate(
            camera,
            frame,
            0..self.settings.samples.max(1),
            Some(adaptive),
            None,
            None,
        )
    }

    fn integrate(
        &self,
        camera: &Camera,
        frame: &mut Frame,
        range: Range<u32>,
        adaptive: Option<AdaptiveSampling>,
        previous: Option<&mut [Vec4]>,
        lighting: Option<&mut passes::LightPasses>,
    ) -> u64 {
        let width = frame.width;
        let height = frame.height;
        let aspect = frame.aspect();
        let vp = camera.view_projection(aspect);
        let rays = camera.rays(aspect);
        let forward = camera.forward();
        let scale = Vec2::new(2.0 / width as f32, -2.0 / frame.height as f32);
        let clip = |dir: Vec3| {
            let f = forward.dot(dir);
            (camera.near / f, camera.far / f)
        };
        let size = frame.ids.len();
        let linear = if frame.linear.is_empty() {
            None
        } else {
            Some(frame.linear.as_mut_slice())
        };
        // Each worker owns a complete pixel. Only integer path counts are
        // reduced across workers, keeping floating-point results deterministic.
        (
            frame.rgba.par_chunks_exact_mut(4),
            frame.ids.par_iter_mut(),
            frame.depth.par_iter_mut(),
            frame.faces.par_iter_mut(),
            optional_plane(linear, size),
            optional_plane(previous, size),
            passes::LightPasses::outputs(lighting, size),
        )
            .into_par_iter()
            .enumerate()
            .map(
                |(pixel, (rgba, id, depth, face, linear, prior, mut lighting))| {
                    let corner = Vec2::new((pixel % width) as f32, (pixel / width) as f32) * scale
                        + Vec2::new(-1.0, 1.0);
                    let (origin, direction) = rays.ray(corner + scale * 0.5);
                    let center = Ray::new(origin, direction);
                    let (near, far) = clip(direction);
                    let hit = self.bvh.front(self.scene, &center, near, far);
                    (*id, *face, *depth) = match &hit {
                        Some(h) => {
                            let inst = &self.scene.instances[h.instance];
                            (
                                inst.id,
                                inst.mesh.face(h.face),
                                vp.project_point3(origin + direction * h.distance)
                                    .z
                                    .clamp(0.0, 1.0),
                            )
                        }
                        None => (0, 0, f32::INFINITY),
                    };
                    let accumulated = prior.as_deref().copied().unwrap_or_default();
                    let mut sum = accumulated.truncate();
                    let mut opacity = accumulated.w;
                    let mut count = range.start;
                    if self.settings.samples <= 1 && camera.lens_radius == 0.0 {
                        let sample = Sample::new(pixel, self.settings.seed, 0);
                        let (primary, alpha) =
                            self.bvh.primary(self.scene, &center, hit, far, sample);
                        (sum, opacity) = self.path(
                            CameraSegment {
                                ray: center,
                                next: primary,
                                flight: None,
                                near,
                                far,
                            },
                            alpha,
                            sample,
                            lighting.as_mut(),
                        );
                        count = 1;
                    } else {
                        let mut moments = Moments::default();
                        for i in range.clone() {
                            let sample = Sample::new(pixel, self.settings.seed, i);
                            let jitter = if self.settings.samples <= 1 {
                                Vec2::splat(0.5)
                            } else {
                                // Separable tent filter matching the GPU film footprint.
                                // Truncate and renormalize the CDF where the tent crosses the film.
                                let crop = |edge: bool| if edge { 0.125 } else { 0. };
                                let x = pixel % width;
                                let y = pixel / width;
                                let lo = Vec2::new(crop(x == 0), crop(y == 0));
                                let hi = Vec2::ONE
                                    - Vec2::new(crop(x + 1 == width), crop(y + 1 == height));
                                let d = (lo + sample.pair(0) * (hi - lo)) * 2. - Vec2::ONE;
                                Vec2::splat(0.5)
                                    + d.signum() * d.abs().map(|v| 1. - (1. - v).sqrt())
                            };
                            let disk = if camera.lens_radius > 0.0 {
                                sample.disk(2)
                            } else {
                                Vec2::ZERO
                            };
                            let (o, d) = rays.pupil(corner + scale * jitter, disk);
                            let ray = Ray::new(o, d);
                            let (near, far) = clip(d);
                            let first = self.bvh.intersect(&ray, near, far, false);
                            let (primary, alpha) =
                                self.bvh.primary(self.scene, &ray, first, far, sample);
                            let (value, alpha) = self.path(
                                CameraSegment {
                                    ray,
                                    next: primary,
                                    flight: None,
                                    near,
                                    far,
                                },
                                alpha,
                                sample,
                                lighting.as_mut(),
                            );
                            sum += value;
                            if self.transparent {
                                opacity += alpha;
                            }
                            count += 1;
                            if adaptive.is_some_and(|options| {
                                moments.converged(
                                    value.extend(if self.transparent { alpha } else { 1.0 }),
                                    count,
                                    options,
                                )
                            }) {
                                break;
                            }
                        }
                    }
                    if let Some(s) = prior {
                        *s = sum.extend(opacity);
                    }
                    // Sum associated light first, then unassociate exactly
                    // once per pixel before tone mapping the straight color.
                    let divisor = if self.transparent && opacity > 0.0 {
                        opacity
                    } else {
                        count as f32
                    };
                    let color = sum / divisor;
                    if let Some(mut layers) = lighting {
                        layers.scale(1.0 / divisor);
                    }
                    if let Some(out) = linear {
                        *out = color;
                    }
                    rgba.copy_from_slice(&self.scene.lighting.rgba(color));
                    if self.transparent {
                        rgba[3] = (opacity / count as f32 * 255.0).round() as u8;
                    }
                    u64::from(count - range.start)
                },
            )
            .sum()
    }
}

fn optional_plane<T: Send>(
    data: Option<&mut [T]>,
    size: usize,
) -> impl IndexedParallelIterator<Item = Option<&mut T>> {
    match data {
        Some(plane) => Either::Left(plane.par_iter_mut().map(Some)),
        None => Either::Right((0..size).into_par_iter().map(|_| None)),
    }
}

#[cfg(test)]
mod tests;

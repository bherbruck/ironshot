//! First-surface data and anti-aliased object coverage for compositing.
//! Neighboring poses are explicit so a seek never depends on render order.
use super::{Bvh, Ray, Sample, bvh::Hit};
use crate::{Camera, Instance, Scene, camera::CameraRays};
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use std::collections::HashMap;

mod materials;
pub use materials::MaterialIds;
mod groups;
mod lighting;
pub use groups::{LightGroups, LightSource};
pub use lighting::{LightPass, LightPasses, LightSample};
pub(super) use lighting::{PixelLayers, Recorder};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Scene(#[from] crate::SceneError),
    #[error("invalid pass camera, sample count or shutter weight")]
    Invalid,
    #[error("pass dimensions must be positive and fit the 16-megapixel pass budget")]
    Size,
    #[error("lighting passes require matching frame sizes or an integer supersampling factor")]
    Mismatch,
    #[error(
        "light group names must have 1 to 64 ASCII letters, digits, hyphens or underscores, excluding reserved name Other"
    )]
    GroupName,
    #[error("at most 31 named light groups are supported in addition to Other")]
    GroupLimit,
    #[error("light source {0:?} has already been assigned to a group")]
    DuplicateSource(LightSource),
    #[error("light source {0:?} does not exist in this scene")]
    MissingSource(LightSource),
    #[error("light group assignments must match across shutter taps")]
    GroupMismatch,
    #[error("material mattes require a nonzero material ID for every visible part")]
    MaterialId,
    #[error("invalid coverage length, ID, rank or weight")]
    Coverage,
    #[error("invalid surface length, part ID or sample data")]
    Surface,
}

/// Center ray sample. Background pixels have part ID zero and zero vectors.
#[derive(Clone, Copy, Default, Debug)]
pub struct Surface {
    pub part: u32,
    pub face: u32,
    pub triangle: u32,
    pub barycentric: Vec3,
    pub position: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
    pub albedo: Vec3,
    pub emission: Vec3,
    pub roughness: f32,
    pub metallic: f32,
    /// Distance along a normalized camera ray in world units.
    pub depth: f32,
    /// Displacement to the previous and next poses in pixels, positive Y down.
    pub previous: Vec2,
    pub next: Vec2,
    /// Whether the corresponding point has positive coverage and projects
    /// in front of its camera. Does not test occlusion by other objects.
    pub valid: [bool; 2],
}

/// The six largest object contributions. IDs remain exact, including when
/// multiple objects share a pixel. A translucent layer contributes its
/// opacity times the transmittance of all earlier layers. Unused entries
/// and the backdrop are zero.
#[derive(Clone, Copy, Default, Debug)]
pub struct Coverage(pub [(u32, f32); 6]);

#[derive(Clone, Copy)]
pub struct View<'a> {
    pub scene: &'a Scene,
    pub camera: &'a Camera,
}
impl<'a> View<'a> {
    pub fn new(scene: &'a Scene, camera: &'a Camera) -> Self {
        Self { scene, camera }
    }
    fn validate(self) -> Result<(), Error> {
        self.scene.validate()?;
        if !self.camera.is_valid() {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

/// Geometry at one timestamp, with optional previous/next animation poses.
/// Reuse the same object IDs and triangle topology across all three views.
pub struct Passes {
    size: [u32; 2],
    surfaces: Vec<Surface>,
    coverage: Vec<Coverage>,
    material_coverage: Option<Vec<Coverage>>,
    materials: Option<MaterialIds>,
}

// Map indices once instead of searching the other scene for every hit.
struct Neighbor<'a> {
    camera: CameraRays,
    instances: Vec<Option<&'a Instance>>,
}
impl<'a> Neighbor<'a> {
    fn new(current: &Scene, view: View<'a>, aspect: f32) -> Result<Self, Error> {
        view.validate()?;
        let by_id = view
            .scene
            .instances
            .iter()
            .filter(|i| i.visible)
            .map(|i| (i.id, i))
            .collect::<HashMap<_, _>>();
        let instances = current
            .instances
            .iter()
            .map(|i| {
                let other = *by_id.get(&i.id)?;
                (std::sync::Arc::ptr_eq(&i.mesh, &other.mesh)
                    || i.mesh.indices() == other.mesh.indices())
                .then_some(other)
            })
            .collect();
        Ok(Self {
            camera: view.camera.rays(aspect),
            instances,
        })
    }
    fn project(&self, hit: &Hit) -> Option<Vec2> {
        let part = self.instances[hit.instance]?;
        if part.coverage(hit.face, hit.weights) <= 0.0 {
            return None;
        }
        let [a, b, c] = part.mesh.indices()[hit.face].map(|i| part.mesh.positions()[i as usize]);
        let w = hit.weights;
        let p = part.transform.transform_point3(a * w.x + b * w.y + c * w.z);
        Some(self.camera.project(p)?.uv)
    }
}

struct Visibility<'a> {
    view: View<'a>,
    rays: CameraRays,
    forward: Vec3,
    bvh: Bvh,
}

fn sampled_surface(
    part: &Instance,
    hit: &Hit,
    smooth: Vec3,
    view: Vec3,
) -> (crate::Material, Vec3) {
    let (mat, mapped) = part.surface(hit.face, hit.weights, smooth);
    let normal = if mapped.dot(view) > 0. && mapped.dot(hit.normal) > 0. {
        mapped
    } else {
        smooth
    };
    (mat, normal)
}

/// Resolve just the two denoising planes from the beauty frame's center
/// picks. No motion-vector records, ranked mattes or scene traversal.
#[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
pub(crate) fn picked_surfaces<'a>(
    frame: &'a crate::Frame,
    scene: &'a Scene,
    camera: &'a Camera,
) -> impl Fn(usize) -> Option<(Vec3, Vec3)> + Sync + 'a {
    let picks = super::bvh::PickGeometry::new(scene);
    let rays = camera.rays(frame.aspect());
    let forward = camera.forward();
    let vp = camera.view_projection(frame.aspect());
    let scale = Vec2::new(2., -2.) / Vec2::new(frame.width as f32, frame.height as f32);
    move |pixel| {
        let id = frame.ids[pixel];
        if id == 0 {
            return None;
        }
        let xy = Vec2::new((pixel % frame.width) as f32, (pixel / frame.width) as f32);
        let corner = xy * scale + Vec2::new(-1., 1.);
        let (origin, direction) = rays.ray(corner + scale * 0.5);
        let ray = Ray::new(origin, direction);
        let f = direction.dot(forward);
        let clip = camera.near / f..camera.far / f;
        let (hit, smooth) = picks.resolve(scene, id, frame.faces[pixel], &ray, clip)?;
        // At a silhouette a GPU edge tie can put a different surface under
        // the same CAD label. Never substitute the far side of a glass shell.
        let depth = vp.project_point3(origin + direction * hit.distance).z;
        if !depth.is_finite() || (depth - frame.depth[pixel]).abs() > 64. * f32::EPSILON {
            return None;
        }
        let (mat, normal) =
            sampled_surface(&scene.instances[hit.instance], &hit, smooth, -direction);
        Some((mat.albedo, normal))
    }
}

impl<'a> Visibility<'a> {
    fn new(view: View<'a>, aspect: f32, mut bvh: Bvh) -> Result<Self, Error> {
        view.validate()?;
        bvh.update(view.scene);
        Ok(Self {
            view,
            rays: view.camera.rays(aspect),
            forward: view.camera.forward(),
            bvh,
        })
    }
    fn hit(&self, ndc: Vec2, lens: Vec2) -> Option<(Ray, Hit)> {
        let (o, d) = if lens == Vec2::ZERO {
            self.rays.ray(ndc)
        } else {
            self.rays.pupil(ndc, lens)
        };
        let ray = Ray::new(o, d);
        let f = d.dot(self.forward);
        let camera = self.view.camera;
        let hit = self
            .bvh
            .front(self.view.scene, &ray, camera.near / f, camera.far / f)?;
        Some((ray, hit))
    }

    fn surface(
        &self,
        ndc: Vec2,
        dimensions: Vec2,
        neighbors: &[Option<Neighbor<'_>>; 2],
    ) -> Option<Surface> {
        let (ray, hit) = self.hit(ndc, Vec2::ZERO)?;
        let part = &self.view.scene.instances[hit.instance];
        let mesh = &part.mesh;
        let smooth = self
            .bvh
            .smooth_normal(self.view.scene, &hit, -ray.direction);
        let (mat, normal) = sampled_surface(part, &hit, smooth, -ray.direction);
        let w = hit.weights;
        let uv = mesh
            .uvs()
            .map(|uvs| {
                let [a, b, c] = mesh.indices()[hit.face].map(|i| uvs[i as usize]);
                a * w.x + b * w.y + c * w.z
            })
            .unwrap_or_default();
        let position = ray.origin + ray.direction * hit.distance;
        let [prev, next] = neighbors.each_ref().map(|other| {
            let current = self.rays.project(position)?.uv;
            let delta = other.as_ref()?.project(&hit)? - current;
            Some(delta * dimensions)
        });
        Some(Surface {
            part: part.id,
            face: mesh.face(hit.face),
            triangle: hit.face as u32,
            barycentric: w,
            position,
            normal,
            uv,
            albedo: mat.albedo,
            emission: mat.emission,
            roughness: mat.roughness,
            metallic: mat.metallic,
            depth: hit.distance,
            previous: prev.unwrap_or_default(),
            next: next.unwrap_or_default(),
            valid: [prev.is_some(), next.is_some()],
        })
    }
}

#[derive(Default)]
struct Tally(Vec<(u32, f32)>);

impl Tally {
    fn add(&mut self, id: u32, amount: f32) {
        if amount <= 0. {
            return;
        }
        if let Some(entry) = self.0.iter_mut().find(|e| e.0 == id) {
            entry.1 += amount;
        } else {
            self.0.push((id, amount));
        }
    }

    fn resolve(&mut self, samples: u32) -> Coverage {
        self.0
            .sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut coverage = Coverage::default();
        for (slot, &(id, n)) in coverage.0.iter_mut().zip(&self.0) {
            *slot = (id, (n / samples as f32).min(1.));
        }
        self.0.clear();
        coverage
    }
}

impl Coverage {
    fn valid(&self) -> bool {
        let mut sum = 0.;
        let mut last = 1.;
        for (i, &(id, weight)) in self.0.iter().enumerate() {
            if !(0. ..=last).contains(&weight)
                || (id == 0) != (weight == 0.)
                || (id != 0 && self.0[..i].iter().any(|p| p.0 == id))
            {
                return false;
            }
            sum += weight;
            last = weight;
        }
        sum <= 1.0001
    }
}

enum Sampling<'a> {
    Camera(&'a [(View<'a>, f32)], u32),
    Resolved(Vec<Coverage>, Vec<Coverage>),
}

impl Passes {
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn surfaces(&self) -> &[Surface] {
        &self.surfaces
    }
    pub fn coverage(&self) -> &[Coverage] {
        &self.coverage
    }

    /// Evaluate pinhole geometry at the center timestamp. The exposure list
    /// controls only coverage and can be empty for a static shutter. Each
    /// view gets 1..=64 spatial samples, including the lens when enabled.
    pub fn render(
        size: [u32; 2],
        center: View<'_>,
        previous: Option<View<'_>>,
        next: Option<View<'_>>,
        exposure: &[(View<'_>, f32)],
        samples: u32,
    ) -> Result<Self, Error> {
        Self::evaluate(
            size,
            center,
            previous,
            next,
            Sampling::Camera(exposure, samples),
            None,
        )
    }

    /// Coverage by material, resolved independently before reducing to six ranks.
    pub fn material_coverage(&self) -> Option<&[Coverage]> {
        self.material_coverage.as_deref()
    }

    pub fn material_ids(&self) -> Option<&MaterialIds> {
        self.materials.as_ref()
    }

    /// Sample both part and material IDs on each lens and shutter ray.
    pub fn render_with_materials(
        size: [u32; 2],
        center: View<'_>,
        previous: Option<View<'_>>,
        next: Option<View<'_>>,
        exposure: &[(View<'_>, f32)],
        samples: u32,
        materials: &MaterialIds,
    ) -> Result<Self, Error> {
        Self::evaluate(
            size,
            center,
            previous,
            next,
            Sampling::Camera(exposure, samples),
            Some(materials),
        )
    }

    /// Compute only the center surfaces and motion, attaching two already
    /// sampled ranked matte images in row-major order, e.g. from the GPU.
    pub fn from_coverage(
        size: [u32; 2],
        center: View<'_>,
        previous: Option<View<'_>>,
        next: Option<View<'_>>,
        objects: Vec<Coverage>,
        finishes: Vec<Coverage>,
        materials: &MaterialIds,
    ) -> Result<Self, Error> {
        Self::evaluate(
            size,
            center,
            previous,
            next,
            Sampling::Resolved(objects, finishes),
            Some(materials),
        )
    }

    /// Assemble independently captured center surfaces and ranked mattes
    /// in row-major order. No geometry or camera traversal is performed.
    /// The ID table must cover every contributing part across all poses.
    pub fn from_surfaces(
        size: [u32; 2],
        surfaces: Vec<Surface>,
        objects: Vec<Coverage>,
        finishes: Vec<Coverage>,
        materials: &MaterialIds,
    ) -> Result<Self, Error> {
        let len = Self::pixel_count(size)?;
        if surfaces.len() != len
            || !surfaces.par_iter().all(|s| {
                (s.part == 0 || materials.get(s.part) != 0)
                    && s.position.is_finite()
                    && s.normal.is_finite()
                    && s.uv.is_finite()
                    && s.barycentric.is_finite()
                    && s.albedo.is_finite()
                    && s.emission.is_finite()
                    && s.roughness.is_finite()
                    && s.metallic.is_finite()
                    && s.depth.is_finite()
                    && s.depth >= 0.
                    && s.previous.is_finite()
                    && s.next.is_finite()
            })
        {
            return Err(Error::Surface);
        }
        let known = materials.finishes();
        if objects.len() != len
            || finishes.len() != len
            || !objects.par_iter().zip(&finishes).all(|(o, f)| {
                o.valid()
                    && f.valid()
                    && o.0.iter().all(|&(id, _)| id == 0 || materials.get(id) != 0)
                    && f.0.iter().all(|&(id, _)| id == 0 || known.contains(&id))
            })
        {
            return Err(Error::Coverage);
        }
        Ok(Self {
            size,
            surfaces,
            coverage: objects,
            material_coverage: Some(finishes),
            materials: Some(materials.clone()),
        })
    }

    fn pixel_count([width, height]: [u32; 2]) -> Result<usize, Error> {
        if width == 0 || height == 0 || width > 8192 || height > 8192 || width * height > 16_777_216
        {
            return Err(Error::Size);
        }
        Ok((width * height) as usize)
    }

    fn evaluate(
        size: [u32; 2],
        center: View<'_>,
        previous: Option<View<'_>>,
        next: Option<View<'_>>,
        sampling: Sampling<'_>,
        materials: Option<&MaterialIds>,
    ) -> Result<Self, Error> {
        let [width, height] = size;
        let len = Self::pixel_count(size)?;
        if let Some(ids) = materials {
            ids.validate(center.scene)?;
        }
        let dimensions = Vec2::new(width as f32, height as f32);
        let aspect = dimensions.x / dimensions.y;
        let scale = Vec2::new(2., -2.) / dimensions;
        let neighbors = [
            previous
                .map(|v| Neighbor::new(center.scene, v, aspect))
                .transpose()?,
            next.map(|v| Neighbor::new(center.scene, v, aspect))
                .transpose()?,
        ];
        let view = Visibility::new(center, aspect, Bvh::default())?;
        let corner = |pixel: usize| {
            Vec2::new(
                (pixel % width as usize) as f32,
                (pixel / width as usize) as f32,
            ) * scale
                + Vec2::new(-1., 1.)
        };
        let surface_at = |pixel| {
            view.surface(corner(pixel) + scale * 0.5, dimensions, &neighbors)
                .unwrap_or_default()
        };
        let (exposure, samples) = match sampling {
            Sampling::Resolved(objects, finishes) => {
                if objects.len() != len || finishes.len() != len {
                    return Err(Error::Coverage);
                }
                return Self::from_surfaces(
                    size,
                    (0..len).into_par_iter().map(surface_at).collect(),
                    objects,
                    finishes,
                    materials.ok_or(Error::MaterialId)?,
                );
            }
            Sampling::Camera(taps, samples) => (taps, samples),
        };
        if !(1..=64).contains(&samples) || exposure.len() > 16 {
            return Err(Error::Invalid);
        }
        let mut taps = Vec::new();
        let mut total = 0.;
        for &(pose, weight) in exposure {
            if weight < 0. || !weight.is_finite() {
                return Err(Error::Invalid);
            }
            if weight == 0. {
                continue;
            }
            if let Some(ids) = materials {
                ids.validate(pose.scene)?;
            }
            taps.push((Visibility::new(pose, aspect, view.bvh.clone())?, weight));
            total += weight;
        }
        if !exposure.is_empty() && (total <= 0. || !total.is_finite()) {
            return Err(Error::Invalid);
        }
        let mut views = taps.iter().map(|(v, w)| (v, w / total)).collect::<Vec<_>>();
        if views.is_empty() {
            views.push((&view, 1.));
        }
        let mut surfaces = vec![Surface::default(); len];
        let mut coverage = vec![Coverage::default(); len];
        let mut material_coverage = materials.map(|_| vec![Coverage::default(); len]);
        let finishes = match &mut material_coverage {
            Some(m) => rayon::iter::Either::Left(m.par_iter_mut().map(Some)),
            None => rayon::iter::Either::Right((0..len).into_par_iter().map(|_| None)),
        };
        surfaces
            .par_iter_mut()
            .zip(&mut coverage)
            .zip(finishes)
            .enumerate()
            .for_each_init(
                || (Tally::default(), Tally::default()),
                |(objects, finishes), (pixel, ((surface, coverage), material))| {
                    let corner = corner(pixel);
                    *surface = surface_at(pixel);
                    if samples == 1 && taps.is_empty() && !view.bvh.has_alpha {
                        if surface.part != 0 {
                            coverage.0[0] = (surface.part, 1.);
                            if let (Some(dst), Some(ids)) = (material, materials) {
                                dst.0[0] = (ids.get(surface.part), 1.);
                            }
                        }
                        return;
                    }
                    for (tap, &(pose, weight)) in views.iter().enumerate() {
                        for i in 0..samples {
                            let sample = Sample::new(pixel, tap as u32, i);
                            let offset = if samples == 1 {
                                Vec2::splat(0.5)
                            } else {
                                sample.pair(0)
                            };
                            let disk = if samples > 1 && pose.view.camera.lens_radius > 0. {
                                sample.disk(2)
                            } else {
                                Vec2::ZERO
                            };
                            let Some((ray, hit)) = pose.hit(corner + offset * scale, disk) else {
                                continue;
                            };
                            let scene = pose.view.scene;
                            let mut add = |h: &Hit, amount: f32| {
                                let part = scene.instances[h.instance].id;
                                objects.add(part, amount);
                                if let Some(ids) = materials {
                                    finishes.add(ids.get(part), amount);
                                }
                            };
                            if !pose.bvh.has_alpha {
                                add(&hit, weight);
                                continue;
                            }
                            let far = pose.view.camera.far / ray.direction.dot(pose.forward);
                            let mut remaining = weight;
                            for (h, alpha) in pose.bvh.layers(scene, &ray, Some(hit), far) {
                                add(&h, remaining * alpha);
                                remaining *= 1.0 - alpha;
                                if remaining <= 0.0 {
                                    break;
                                }
                            }
                        }
                    }
                    *coverage = objects.resolve(samples);
                    if let Some(dst) = material {
                        *dst = finishes.resolve(samples);
                    }
                },
            );
        Ok(Self {
            size,
            surfaces,
            coverage,
            material_coverage,
            materials: materials.cloned(),
        })
    }
}

#[cfg(feature = "cycles")]
mod file;
#[cfg(feature = "cycles")]
pub use file::Multilayer;

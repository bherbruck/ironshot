//! Two-level acceleration for animated assemblies. Mesh trees live in
//! object space. Instance bounds and rays are transformed at the top level.
mod alpha;
mod bevel;
#[cfg(test)]
mod tests;
mod tree;
use bevel::{Bevel, Crease};

use crate::{Mesh, Scene};
use glam::{Mat3, Mat4, Vec3};
use std::{collections::HashMap, sync::Arc};
use tree::{Bounds, Tree};
#[derive(Clone, Copy)]
pub(super) struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
    inverse: Vec3,
}

impl Ray {
    pub fn new(origin: Vec3, direction: Vec3) -> Self {
        // Keep products finite on slab boundaries for axis-aligned rays.
        let inverse = direction
            .recip()
            .clamp(Vec3::splat(-1e30), Vec3::splat(1e30));
        Self {
            origin,
            direction,
            inverse,
        }
    }
}

struct Triangle {
    vertex: Vec3,
    ab: Vec3,
    ac: Vec3,
    face: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Hit {
    pub distance: f32,
    pub instance: usize,
    pub face: usize,
    pub weights: Vec3,
    /// World-space geometric normal opposing the incoming ray.
    pub normal: Vec3,
    /// True for rays hitting the exterior of an outward-wound solid.
    pub front_face: bool,
}

impl Triangle {
    fn intersect(&self, instance: usize, ray: &Ray, min: f32, max: f32) -> Option<Hit> {
        let p = ray.direction.cross(self.ac);
        let inv = self.ab.dot(p).recip();
        let t = ray.origin - self.vertex;
        let u = t.dot(p) * inv;
        if !(0.0..=1.0).contains(&u) {
            return None;
        }
        let q = t.cross(self.ab);
        let v = ray.direction.dot(q) * inv;
        if v < 0.0 || u + v > 1.0 {
            return None;
        }
        let distance = self.ac.dot(q) * inv;
        if !(min..max).contains(&distance) {
            return None;
        }
        let normal = self.ab.cross(self.ac) * inv.signum();
        Some(Hit {
            distance,
            instance,
            face: self.face,
            weights: Vec3::new(1.0 - u - v, u, v),
            normal,
            front_face: inv > 0.0,
        })
    }
}

fn mesh_tree(mesh: &Mesh) -> Tree<Triangle> {
    let mut triangles = Vec::with_capacity(mesh.indices().len());
    let mut boxes = Vec::with_capacity(mesh.indices().len());
    for (face, indices) in mesh.indices().iter().enumerate() {
        let [a, b, c] = indices.map(|i| mesh.positions()[i as usize]);
        let (ab, ac) = (b - a, c - a);
        if !ab.cross(ac).length_squared().is_normal() {
            continue;
        }
        triangles.push(Triangle {
            vertex: a,
            ab,
            ac,
            face,
        });
        boxes.push(Bounds {
            lo: a.min(b).min(c),
            hi: a.max(b).max(c),
        });
    }
    Tree::new(triangles, boxes)
}

#[derive(Clone)]
struct Placement {
    mesh: Arc<Mesh>,
    geometry: Option<Arc<Tree<Triangle>>>,
    edges: Option<Arc<Tree<Crease>>>,
    visible: bool,
    model: Mat4,
    inverse: Mat3,
    bounds: Bounds,
}

impl Placement {
    fn set_pose(&mut self, model: Mat4) {
        self.model = model;
        let linear = Mat3::from_mat4(model);
        self.inverse = linear.inverse();
        if let Some(local) = self.geometry.as_ref().and_then(|g| g.bounds()) {
            let center = model.transform_point3(local.lo * 0.5 + local.hi * 0.5);
            let radius = linear.abs() * (local.hi * 0.5 - local.lo * 0.5);
            self.bounds = Bounds {
                lo: center - radius,
                hi: center + radius,
            }
            .padded();
        }
    }

    fn local_ray(&self, ray: &Ray) -> Ray {
        // Subtract the translation first to limit cancellation for CAD
        // models far from the origin. Retain the unnormalized direction
        // so the ray parameter stays in world units under nonuniform scale.
        Ray::new(
            self.inverse * (ray.origin - self.model.w_axis.truncate()),
            self.inverse * ray.direction,
        )
    }
}

/// Work performed by the most recent [`Bvh::update`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BvhStats {
    /// Distinct indexed meshes, including temporarily hidden cached parts.
    pub meshes: usize,
    /// Nondegenerate triangles stored across those meshes, counted once.
    pub triangles: usize,
    /// Visible, nonempty instances in the top-level tree.
    pub instances: usize,
    /// Number of newly constructed mesh trees.
    pub built_meshes: usize,
    /// True if the existing top-level partition was reused.
    pub refit: bool,
}

/// Reusable two-level bounding volume hierarchy. Clone a mesh's `Arc`
/// when placing repeated parts to build and store their triangles once.
/// Cloning this cache shares its immutable mesh trees.
///
/// [`super::PathTracer::prepare_cached`] updates this cache automatically.
/// Keep one cache across animation frames, including when scrubbing backwards.
#[derive(Clone, Default)]
pub struct Bvh {
    placements: Vec<Placement>,
    top: Tree<usize>,
    stats: BvhStats,
    bevel: Option<Bevel>,
    pub(super) has_alpha: bool,
}

impl Bvh {
    /// Build the initial index of a validated scene.
    pub fn new(scene: &Scene) -> Self {
        let mut cache = Self::default();
        cache.rebuild(scene);
        cache
    }

    pub fn stats(&self) -> BvhStats {
        self.stats
    }

    /// Synchronize with a validated scene. Transform-only updates refit
    /// bounds in place. Adding, hiding, removing or replacing geometry
    /// rebuilds the top level while preserving surviving mesh trees.
    pub fn update(&mut self, scene: &Scene) -> BvhStats {
        let same_layout = self.placements.len() == scene.instances.len()
            && self
                .placements
                .iter()
                .zip(&scene.instances)
                .all(|(old, new)| old.visible == new.visible && Arc::ptr_eq(&old.mesh, &new.mesh));
        if !same_layout {
            self.rebuild(scene);
            return self.stats;
        }
        // Material and texture edits do not require a geometry rebuild.
        self.has_alpha = alpha::enabled(scene);
        let mut moved = false;
        for (part, item) in self.placements.iter_mut().zip(&scene.instances) {
            if item.visible && part.model != item.transform {
                part.set_pose(item.transform);
                moved = true;
            }
        }
        if moved {
            self.top.refit(|&index| self.placements[index].bounds);
        }
        self.stats.built_meshes = 0;
        self.stats.refit = true;
        self.stats
    }

    fn rebuild(&mut self, scene: &Scene) {
        self.has_alpha = alpha::enabled(scene);
        // Arc pointers identify immutable meshes. The previous placements
        // stay alive while the maps are consulted, preventing address reuse.
        let previous: HashMap<_, _> = self
            .placements
            .iter()
            .filter_map(|p| {
                Some((
                    Arc::as_ptr(&p.mesh),
                    (p.geometry.as_ref()?, p.edges.as_ref()),
                ))
            })
            .collect();
        let mut unique = HashMap::new();
        let mut stats = BvhStats::default();
        let mut placements = Vec::with_capacity(scene.instances.len());
        let mut indices = Vec::new();
        let mut boxes = Vec::new();
        for (index, item) in scene.instances.iter().enumerate() {
            let key = Arc::as_ptr(&item.mesh);
            let geometry = (item.visible || previous.contains_key(&key)).then(|| {
                let tree = unique.entry(key).or_insert_with(|| {
                    let tree = match previous.get(&key) {
                        Some((old, _)) => Arc::clone(old),
                        None => {
                            stats.built_meshes += 1;
                            Arc::new(mesh_tree(&item.mesh))
                        }
                    };
                    stats.triangles += tree.items.len();
                    tree
                });
                Arc::clone(tree)
            });
            let mut part = Placement {
                mesh: item.mesh.clone(),
                geometry,
                edges: previous.get(&key).and_then(|(_, edges)| edges.cloned()),
                visible: item.visible,
                model: Mat4::IDENTITY,
                inverse: Mat3::IDENTITY,
                bounds: Bounds::default(),
            };
            if item.visible && part.geometry.as_ref().is_some_and(|g| !g.items.is_empty()) {
                part.set_pose(item.transform);
                indices.push(index);
                boxes.push(part.bounds);
            }
            placements.push(part);
        }
        stats.instances = indices.len();
        stats.meshes = unique.len();
        self.placements = placements;
        self.top = Tree::new(indices, boxes);
        self.stats = stats;
        if self.bevel.is_some() {
            self.sync_edges();
        }
    }

    pub(super) fn smooth_normal(&self, scene: &Scene, hit: &Hit, view: Vec3) -> Vec3 {
        let mesh = &scene.instances[hit.instance].mesh;
        let part = &self.placements[hit.instance];
        let local = if let Some(normals) = mesh.normals() {
            let [a, b, c] = mesh.indices()[hit.face].map(|i| normals[i as usize]);
            let w = hit.weights;
            a * w.x + b * w.y + c * w.z
        } else if self.bevel.is_some() {
            let [a, b, c] = mesh.indices()[hit.face].map(|i| mesh.positions()[i as usize]);
            (b - a).cross(c - a).normalize()
        } else {
            return hit.normal;
        };
        let local = self
            .bevel
            .map_or(local, |filter| filter.shade(part, hit, local));
        let n = (self.placements[hit.instance].inverse.transpose() * local).normalize_or_zero();
        let n = if n.dot(hit.normal) < 0. { -n } else { n };
        if n.dot(view) > 0. { n } else { hit.normal }
    }

    /// Interior transport must find a boundary of the original solid, even
    /// if other parts intersect or lie entirely within its volume.
    pub(super) fn boundary(&self, instance: usize, ray: &Ray, max: f32) -> Option<Hit> {
        let part = &self.placements[instance];
        let local = part.local_ray(ray);
        let mut hit =
            part.geometry
                .as_ref()?
                .intersect(&local, 0.0, max, false, |tri, limit| {
                    tri.intersect(instance, &local, 0.0, limit)
                })?;
        hit.normal = (part.inverse.transpose() * hit.normal).try_normalize()?;
        Some(hit)
    }

    pub(super) fn intersect(&self, ray: &Ray, min: f32, max: f32, shadow: bool) -> Option<Hit> {
        self.intersect_if(ray, min, max, shadow, |_| true)
    }

    fn intersect_if(
        &self,
        ray: &Ray,
        min: f32,
        max: f32,
        shadow: bool,
        accept: impl Fn(&Hit) -> bool,
    ) -> Option<Hit> {
        let mut hit = self.top.intersect(ray, min, max, shadow, |&index, far| {
            let part = &self.placements[index];
            part.bounds.entry(ray, min, far)?;
            let local = part.local_ray(ray);
            part.geometry
                .as_ref()?
                .intersect(&local, min, far, shadow, |tri, limit| {
                    tri.intersect(index, &local, min, limit).filter(&accept)
                })
        })?;
        // Compute the normal only for the winning primitive. Front/back
        // classification happens in object space so a reflection preserves
        // the distinction between entering and leaving a closed medium.
        let normal_matrix = self.placements[hit.instance].inverse.transpose();
        hit.normal = (normal_matrix * hit.normal).try_normalize()?;
        Some(hit)
    }
}

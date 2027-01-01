//! Bind the CPU kernel to the row layout emitted by geometry::strands.
//! Build the axis once per row rather than differentiating each triangle.
//! This keeps a tapered lock's highlight continuous across the UV seam.

use super::{
    PreparedScene,
    bvh::{Hit, Ray},
};
use crate::{
    Instance,
    hair::{Fiber, FiberBsdf, FiberError},
};
use glam::{Mat3, Vec3};

#[cfg(test)]
mod tests;

pub(crate) struct Binding {
    index: usize,
    model: Fiber,
    pub(crate) columns: usize,
    pub(crate) tube: bool,
    pub(crate) rows: Vec<Section>,
}

#[derive(Default)]
pub(crate) struct Section {
    pub(crate) strand: u32,
    pub(crate) center: Vec3,
    pub(crate) tangent: Vec3,
    pub(crate) across: Vec3,
}

pub(super) struct Event {
    pub kernel: FiberBsdf,
    binding: usize,
    strand: u32,
    tube: bool,
    offset: Vec3,
}

impl PreparedScene<'_> {
    /// Replace the scattering of a [strand mesh](crate::geometry::strands)
    /// with a circular dielectric [Fiber] on the CPU. Pass the zero-based
    /// index in [crate::Scene::instances]. Rebinding an index replaces it.
    /// Call after preparing the scene and before training a guiding cache.
    /// The base material supplies emission and alpha coverage. Glass, GGX
    /// and subsurface transport are replaced by the fibre model.
    pub fn with_fiber(mut self, index: usize, model: Fiber) -> Result<Self, FiberError> {
        let instance = self
            .scene
            .instances
            .get(index)
            .ok_or(FiberError::Instance)?;
        let binding = Binding::new(instance, index, model)?;
        match self.fibers.binary_search_by_key(&index, |b| b.index) {
            Ok(i) => self.fibers[i] = binding,
            Err(i) => self.fibers.insert(i, binding),
        }
        Ok(self)
    }

    pub(super) fn fiber_event(&self, hit: &Hit, view: Vec3, offset: Vec3) -> Option<Event> {
        let i = self
            .fibers
            .binary_search_by_key(&hit.instance, |b| b.index)
            .ok()?;
        let binding = &self.fibers[i];
        let part = &self.scene.instances[hit.instance];
        let mesh = &part.mesh;
        let mut tangent = Vec3::ZERO;
        let ids = mesh.indices()[hit.face].map(|i| i as usize);
        let uv = mesh.uvs()?;
        let rows = ids.map(|id| &binding.rows[id / binding.columns]);
        for (row, weight) in rows.into_iter().zip(hit.weights.to_array()) {
            tangent += weight * row.tangent;
        }
        let tangent = tangent.try_normalize().unwrap_or(rows[0].tangent);
        let side = tangent.cross(view).normalize_or_zero();
        let h = if binding.tube {
            // Normalize by the actual projected span of each polygon.
            // Dividing by a circular radius biases grazing highlights as
            // coarse triangular and square tubes rotate past the camera.
            let local_side = Mat3::from_mat4(part.transform).transpose() * side;
            let mut span = (0., 0.);
            let mut previous = usize::MAX;
            let mut h = 0.;
            for (i, id) in ids.into_iter().enumerate() {
                let base = id / binding.columns * binding.columns;
                let project = |p: Vec3| (p - rows[i].center).dot(local_side);
                if previous != base {
                    previous = base;
                    let ring = &mesh.positions()[base..base + binding.columns - 1];
                    span = ring
                        .iter()
                        .map(|&p| project(p))
                        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), x| {
                            (lo.min(x), hi.max(x))
                        });
                }
                let (lo, hi) = span;
                if hi > lo {
                    let u = (project(mesh.positions()[id]) - lo) / (hi - lo);
                    h += hit.weights[i] * (2. * u - 1.);
                }
            }
            h
        } else {
            let mut across = Vec3::ZERO;
            let mut width = 0.;
            for (i, id) in ids.into_iter().enumerate() {
                across += hit.weights[i] * rows[i].across;
                width += hit.weights[i] * (2. * uv[id].x - 1.);
            }
            width * across.dot(side).signum()
        };
        Some(Event {
            kernel: binding.model.prepare(tangent, view, h.clamp(-1., 1.)),
            binding: i,
            strand: rows[0].strand,
            tube: binding.tube && hit.front_face,
            offset,
        })
    }
}

impl Event {
    /// Scattering already includes all internal reflections. A ray sent
    /// through a tube must bypass the opposite wall exactly once. Never
    /// skip a different guide or another surface inside this chord.
    pub fn spawn(&self, scene: &PreparedScene<'_>, position: Vec3, dir: Vec3) -> Ray {
        if dir.dot(self.offset) >= 0. {
            return Ray::new(position + self.offset, dir);
        }
        let mut ray = Ray::new(position - self.offset, dir);
        let binding = &scene.fibers[self.binding];
        if self.tube
            && let Some(exit) = scene.bvh.intersect(&ray, 0., f32::INFINITY, false)
            && exit.instance == binding.index
            && !exit.front_face
        {
            let mesh = &scene.scene.instances[exit.instance].mesh;
            let vertex = mesh.indices()[exit.face][0] as usize;
            if binding.rows[vertex / binding.columns].strand == self.strand {
                ray.origin += exit.distance * dir - self.offset.length() * exit.normal;
            }
        }
        ray
    }
}

impl Binding {
    pub(crate) fn new(part: &Instance, index: usize, model: Fiber) -> Result<Self, FiberError> {
        if !model.is_valid() {
            return Err(FiberError::Parameters);
        }
        if part.material.transmission != 0. {
            return Err(FiberError::Transmission);
        }
        let mesh = &part.mesh;
        let uv = mesh.uvs().ok_or(FiberError::Geometry)?;
        let columns = uv
            .iter()
            .position(|u| u.x == 1.)
            .ok_or(FiberError::Geometry)?
            + 1;
        if columns < 2 || !uv.len().is_multiple_of(columns) {
            return Err(FiberError::Geometry);
        }
        let positions = mesh.positions();
        let tube = positions[0] == positions[columns - 1];
        if tube && columns < 4 {
            return Err(FiberError::Geometry);
        }
        let mut rows = Vec::with_capacity(uv.len() / columns);
        for (points, tex) in positions
            .chunks_exact(columns)
            .zip(uv.chunks_exact(columns))
        {
            let first = points[0];
            let last = points[columns - 1];
            let v = tex[0].y;
            if tube != (first == last)
                || tex[0].x != 0.
                || tex[columns - 1].x != 1.
                || tex.iter().any(|p| p.y != v)
                || tex.windows(2).any(|p| p[0].x >= p[1].x)
            {
                return Err(FiberError::Geometry);
            }
            let center = if tube {
                first
                    + points[1..columns - 1]
                        .iter()
                        .map(|&p| p - first)
                        .sum::<Vec3>()
                        / (columns - 1) as f32
            } else {
                first.midpoint(last)
            };
            rows.push(Section {
                center,
                across: part.transform.transform_vector3(last - first),
                ..Default::default()
            });
        }
        // A reset of V identifies the next guide even after an import
        // that drops CAD face labels or changes the order of triangles.
        let mut strand = 0;
        for i in 0..rows.len() {
            let v = uv[i * columns].y;
            let start = i == 0 || uv[(i - 1) * columns].y == 1.;
            let end = i + 1 == rows.len() || uv[(i + 1) * columns].y == 0.;
            if start != (v == 0.) || end != (v == 1.) || (!start && uv[(i - 1) * columns].y >= v) {
                return Err(FiberError::Geometry);
            }
            strand += u32::from(start);
            rows[i].strand = strand;
            let a = if start { i } else { i - 1 };
            let b = if end { i } else { i + 1 };
            let chord = rows[b].center - rows[a].center;
            rows[i].tangent = part
                .transform
                .transform_vector3(chord)
                .try_normalize()
                .ok_or(FiberError::Geometry)?;
        }
        Ok(Self {
            index,
            model,
            columns,
            tube,
            rows,
        })
    }
}

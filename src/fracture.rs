//! Deterministic Voronoi fracture for watertight convex solids.
//!
//! Adapted from Bloodshot's `voronoi_solid` and `voronoi_solid_poly`.
//! A shard's mesh is centered on its center of mass. Its pivot restores
//! the original source coordinates. The geometry uses flat shading and
//! preserves source face labels through [`Surface`], without copying UVs.
//!
//! ```
//! use ironshot::{fracture::{voronoi, Options}, geometry, glam::Vec3};
//! let blank = geometry::cuboid(Vec3::splat(2.0))?;
//! let sites = [-Vec3::X * 0.5, Vec3::X * 0.5];
//! let split = voronoi(&blank, &sites, Options::default())?;
//! assert_eq!(split.shards.len(), 2);
//! assert!((split.adjacency[0].area - 4.0).abs() < 1e-9);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod poly;
mod seeds;
#[cfg(test)]
mod tests;

use crate::{
    Instance, Material, Mesh, MeshError,
    rigid::{Body, RigidError, Shape, World},
};
use glam::{DVec3, Mat4, Vec3};
use poly::Poly;
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FractureError {
    #[error("expected an outward-wound, closed, connected convex triangle mesh")]
    InvalidSolid,
    #[error("density and all anisotropy factors must be finite and positive")]
    Options,
    #[error("expected 1 to 4096 distinct sites strictly inside the solid")]
    Sites,
    #[error("impact point must lie inside or on the solid")]
    Impact,
    #[error("degenerate cut or insufficient precision, separate the sites or rescale the model")]
    Precision,
    #[error(transparent)]
    Mesh(#[from] MeshError),
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Uniform density in kilograms per cubic scene unit.
    pub density: f32,
    /// Distance multipliers. Smaller components stretch cells along that axis.
    pub anisotropy: Vec3,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            density: 1.,
            anisotropy: Vec3::ONE,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Seeds {
    pub count: usize,
    pub seed: u64,
    /// Pull samples toward this source-space point, concentrating smaller
    /// fragments near the impact. Omit to sample uniformly by volume.
    pub impact: Option<Vec3>,
}

impl Default for Seeds {
    fn default() -> Self {
        Self {
            count: 24,
            seed: 1,
            impact: None,
        }
    }
}

/// Provenance of one triangle, retrievable via the fragment's picked face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// Original CAD face label, or the source triangle number.
    Exterior(u32),
    /// Cap shared with the indicated shard index.
    Cut { neighbor: usize },
}

/// One shared face, listed once in ascending shard order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adjacency {
    pub shards: [usize; 2],
    pub area: f64,
    pub center: Vec3,
    /// Unit vector directed from the first cell to the second.
    pub normal: Vec3,
}

#[derive(Clone, Debug)]
pub struct Shard {
    pub mesh: Arc<Mesh>,
    pub surfaces: Vec<Surface>,
    pub site: Vec3,
    /// Center of mass in the source mesh coordinate system.
    pub pivot: Vec3,
    pub volume: f64,
    pub mass: f32,
    /// Radius of a sphere centered at the pivot and tangent to the nearest face.
    pub inner_radius: f32,
    // Computed before clipping and triangulation round vertices to f32.
    face_normals: Arc<[Vec3]>,
}

impl Shard {
    /// Place the intact shard in its original source-space pose.
    pub fn instance(&self, material: Material) -> Instance {
        Instance::new(self.mesh.clone(), material)
            .with_transform(Mat4::from_translation(self.pivot))
    }

    /// Register the exact centered shard hull and return a body with
    /// matching mass and pivot. Add the body to this same world.
    pub fn body(&self, world: &mut World) -> Result<Body, RigidError> {
        Ok(Body {
            mass: self.mass,
            position: self.pivot,
            shape: world.register_hull(&self.mesh, Some(&self.face_normals))?,
            ..Default::default()
        })
    }

    /// A compact collision proxy for [`crate::rigid::World`]. The inscribed
    /// sphere avoids initial overlaps between neighbors. It underestimates
    /// hull extents, so corners can visibly cross a floor or another piece.
    pub fn sphere_body(&self) -> Body {
        Body {
            mass: self.mass,
            position: self.pivot,
            shape: Shape::Sphere {
                radius: self.inner_radius,
            },
            ..Default::default()
        }
    }

    /// Split the exterior and cut surfaces for two materials. A fully
    /// enclosed shard has no exterior. Bind the returned instances to
    /// the same body with [`crate::rigid::World::bind`].
    pub fn instances(
        &self,
        exterior: Material,
        interior: Material,
    ) -> Result<Vec<Instance>, MeshError> {
        let mut output = Vec::new();
        for (cut, material) in [(false, exterior), (true, interior)] {
            let mut remap = vec![None; self.mesh.positions().len()];
            let mut points = Vec::new();
            let mut triangles = Vec::new();
            let mut labels = Vec::new();
            for (face, (&tri, kind)) in self.mesh.indices().iter().zip(&self.surfaces).enumerate() {
                if matches!(kind, Surface::Cut { .. }) != cut {
                    continue;
                }
                triangles.push(tri.map(|i| {
                    *remap[i as usize].get_or_insert_with(|| {
                        points.push(self.mesh.positions()[i as usize]);
                        (points.len() - 1) as u32
                    })
                }));
                labels.push(face as u32);
            }
            if !triangles.is_empty() {
                let mesh = Mesh::new(points, triangles)?.with_faces(labels)?;
                output.push(
                    Instance::new(mesh, material)
                        .with_transform(Mat4::from_translation(self.pivot)),
                );
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug)]
pub struct Fracture {
    /// Ordered by input site. No empty cells are silently dropped.
    pub shards: Vec<Shard>,
    pub adjacency: Vec<Adjacency>,
    pub source_volume: f64,
}

impl Fracture {
    pub fn total_volume(&self) -> f64 {
        self.shards.iter().map(|s| s.volume).sum()
    }
}

/// Generate reproducible interior sites, then construct each capped cell.
pub fn generate(mesh: &Mesh, seeds: Seeds, options: Options) -> Result<Fracture, FractureError> {
    let source = Source::new(mesh, options)?;
    let sites = seeds::sample(&source, seeds)?;
    source.split(&sites)
}

/// Cut a convex mesh using authored site positions in source coordinates.
pub fn voronoi(mesh: &Mesh, sites: &[Vec3], options: Options) -> Result<Fracture, FractureError> {
    let source = Source::new(mesh, options)?;
    if !(1..=4096).contains(&sites.len()) {
        return Err(FractureError::Sites);
    }
    let sites: Vec<_> = sites.iter().map(|&p| source.local(p)).collect();
    source.split(&sites)
}

struct Source {
    solid: Poly,
    origin: DVec3,
    scale: f64,
    options: Options,
}

impl Source {
    fn new(mesh: &Mesh, options: Options) -> Result<Self, FractureError> {
        let Options {
            anisotropy,
            density,
        } = options;
        if !density.is_finite()
            || density <= 0.
            || !anisotropy.is_finite()
            || anisotropy.min_element() <= 0.
        {
            return Err(FractureError::Options);
        }
        // Work in a unit box. This keeps plane tolerances independent of
        // the original units and minimizes cancellation far from the origin.
        let (a, b) = mesh.bounds();
        let origin = (a.as_dvec3() + b.as_dvec3()) * 0.5;
        let scale = (b.as_dvec3() - a.as_dvec3()).max_element();
        if scale <= 0. {
            return Err(FractureError::InvalidSolid);
        }
        let solid = Poly::from_mesh(mesh, origin, scale)?;
        Ok(Self {
            solid,
            origin,
            scale,
            options,
        })
    }

    fn local(&self, p: Vec3) -> DVec3 {
        (p.as_dvec3() - self.origin) / self.scale
    }
    fn world(&self, p: DVec3) -> Vec3 {
        (p * self.scale + self.origin).as_vec3()
    }

    fn cell(&self, sites: &[DVec3], index: usize) -> Result<Poly, FractureError> {
        let mut cell = self.solid.clone();
        let site = sites[index];
        let metric = self.options.anisotropy.as_dvec3();
        let dist2 = |p: DVec3| ((p - site) * metric).length_squared();
        let mut neighbors: Vec<_> = sites
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != index)
            .map(|(i, &p)| (dist2(p), i))
            .collect();
        neighbors.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let bound = |cell: &Poly| cell.points.iter().map(|&p| dist2(p)).fold(0.0, f64::max);
        let mut radius2 = bound(&cell);
        for (d2, j) in neighbors {
            // All further bisectors miss this cell's bounding sphere in
            // scaled coordinates, even for very elongated fragments.
            if d2 > 4.00000001 * radius2 {
                break;
            }
            let delta = sites[j] - site;
            let normal = (delta * metric * metric)
                .try_normalize()
                .ok_or(FractureError::Sites)?;
            cell.clip((sites[j] + site) * 0.5, normal, j)?;
            radius2 = bound(&cell);
        }
        Ok(cell)
    }

    fn split(&self, sites: &[DVec3]) -> Result<Fracture, FractureError> {
        for (i, &site) in sites.iter().enumerate() {
            if !site.is_finite()
                || !self.solid.inside(site)
                || sites[..i].iter().any(|&p| p.distance_squared(site) < 1e-20)
            {
                return Err(FractureError::Sites);
            }
        }
        let source_volume = self.solid.volume_center()?.0 * self.scale.powi(3);
        let mut adjacency = Vec::new();
        let mut shards = Vec::with_capacity(sites.len());
        for (index, &site) in sites.iter().enumerate() {
            let cell = self.cell(sites, index)?;
            let shard = self.shard(&cell, site)?;
            for face in &cell.faces {
                if let Surface::Cut { neighbor } = face.surface
                    && index < neighbor
                {
                    let (area, center) = face.area_center(&cell.points);
                    adjacency.push(Adjacency {
                        shards: [index, neighbor],
                        area: area * self.scale.powi(2),
                        center: self.world(center),
                        normal: face.normal.as_vec3(),
                    });
                }
            }
            shards.push(shard);
        }
        adjacency.sort_unstable_by_key(|edge| edge.shards);
        let split = Fracture {
            shards,
            adjacency,
            source_volume,
        };
        if (split.total_volume() - source_volume).abs() > source_volume * 1e-6 {
            return Err(FractureError::Precision);
        }
        Ok(split)
    }

    fn shard(&self, cell: &Poly, site: DVec3) -> Result<Shard, FractureError> {
        let (volume, center) = cell.volume_center()?;
        let local = |p: DVec3| ((p - center) * self.scale).as_vec3();
        let mut points: Vec<_> = cell.points.iter().copied().map(local).collect();
        let mut triangles = Vec::new();
        let mut surfaces = Vec::new();
        let mut radius = f64::INFINITY;
        let mut face_normals = Vec::new();
        for face in &cell.faces {
            let ring = &face.ring;
            face_normals.extend(std::iter::repeat_n(
                face.normal.as_vec3(),
                if ring.len() == 3 { 1 } else { ring.len() },
            ));
            radius = radius.min(face.normal.dot(cell.points[ring[0]] - center));
            if ring.len() == 3 {
                triangles.push([ring[0] as u32, ring[1] as u32, ring[2] as u32]);
                surfaces.push(face.surface);
            } else {
                // A center fan retains every boundary vertex, including
                // collinear intersections along a triangulated source face.
                let middle = points.len() as u32;
                points.push(local(face.area_center(&cell.points).1));
                let mut prev = ring[ring.len() - 1];
                for &i in ring {
                    triangles.push([middle, prev as u32, i as u32]);
                    surfaces.push(face.surface);
                    prev = i;
                }
            }
        }
        let volume = volume * self.scale.powi(3);
        let mass = (volume * f64::from(self.options.density)) as f32;
        let inner_radius = (radius * self.scale) as f32;
        if !mass.is_finite() || mass <= 0. || !inner_radius.is_finite() || inner_radius <= 0. {
            return Err(FractureError::Precision);
        }
        for tri in &triangles {
            let [a, b, c] = tri.map(|i| points[i as usize].as_dvec3());
            if a.dot((b - a).cross(c - a)) <= 0. {
                return Err(FractureError::Precision);
            }
        }
        let mesh = Arc::new(Mesh::new(points, triangles)?);
        Ok(Shard {
            mesh,
            surfaces,
            pivot: self.world(center),
            volume,
            mass,
            inner_radius,
            face_normals: face_normals.into(),
            site: self.world(site),
        })
    }
}

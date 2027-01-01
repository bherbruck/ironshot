//! Indexed convex polyhedra and plane clipping in f64. Shared input edges
//! reference one intersection vertex even across split render vertices.
use super::{FractureError, Surface};
use crate::Mesh;
use glam::DVec3;
use std::collections::HashMap;

use FractureError::{InvalidSolid, Precision};

#[derive(Clone)]
pub(super) struct Face {
    pub ring: Vec<usize>,
    pub normal: DVec3,
    pub surface: Surface,
}

impl Face {
    pub fn area_center(&self, points: &[DVec3]) -> (f64, DVec3) {
        let first = points[self.ring[0]];
        let mut weighted = DVec3::ZERO;
        let mut area = 0.;
        for edge in self.ring[1..].windows(2) {
            let b = points[edge[0]];
            let c = points[edge[1]];
            let weight = (b - first).cross(c - first).length();
            weighted += weight * (first + b + c);
            area += weight;
        }
        (0.5 * area, weighted / (3. * area))
    }
}

#[derive(Clone)]
pub(super) struct Poly {
    pub points: Vec<DVec3>,
    pub faces: Vec<Face>,
}

impl Poly {
    /// Exact welding of coincident seam positions. Reject open edges,
    /// inconsistent winding, concave dihedrals and disconnected shells.
    pub fn from_mesh(mesh: &Mesh, origin: DVec3, scale: f64) -> Result<Self, FractureError> {
        let mut unique = HashMap::new();
        let mut points = Vec::new();
        let mut sides = HashMap::new();
        let mut faces = Vec::with_capacity(mesh.indices().len());
        for (index, tri) in mesh.indices().iter().enumerate() {
            let [i, j, k] = tri.map(|v| {
                let p = mesh.positions()[v as usize];
                let key = p.to_array().map(|x| if x == 0. { 0 } else { x.to_bits() });
                *unique.entry(key).or_insert_with(|| {
                    points.push((p.as_dvec3() - origin) / scale);
                    points.len() - 1
                })
            });
            let n = (points[j] - points[i])
                .cross(points[k] - points[i])
                .try_normalize()
                .ok_or(InvalidSolid)?;
            for (a, b, c) in [(i, j, k), (j, k, i), (k, i, j)] {
                if sides.insert((a, b), c).is_some() {
                    return Err(InvalidSolid);
                }
            }
            faces.push(Face {
                ring: vec![i, j, k],
                normal: n,
                surface: Surface::Exterior(mesh.face(index)),
            });
        }
        if points.len() < 4 || points.len() + faces.len() != 2 + sides.len() / 2 {
            return Err(InvalidSolid);
        }
        let center = points.iter().copied().sum::<DVec3>() / points.len() as f64;
        for face in &faces {
            let [a, b, c] = [face.ring[0], face.ring[1], face.ring[2]];
            if face.normal.dot(center - points[a]) >= 0. {
                return Err(InvalidSolid);
            }
            for (i, j) in [(a, b), (b, c), (c, a)] {
                let opposite = *sides.get(&(j, i)).ok_or(InvalidSolid)?;
                if face.normal.dot(points[opposite] - points[i]) > 2e-6 {
                    return Err(InvalidSolid);
                }
            }
        }
        Ok(Self { points, faces })
    }

    pub fn inside(&self, p: DVec3) -> bool {
        self.faces
            .iter()
            .all(|f| f.normal.dot(p - self.points[f.ring[0]]) < -1e-11)
    }

    pub fn center(&self) -> DVec3 {
        self.points.iter().copied().sum::<DVec3>() / self.points.len() as f64
    }

    /// Signed tetrahedral volume and first moment about an interior point.
    pub fn volume_center(&self) -> Result<(f64, DVec3), FractureError> {
        let origin = self.center();
        let mut sum = 0.;
        let mut moment = DVec3::ZERO;
        for face in &self.faces {
            let a = self.points[face.ring[0]] - origin;
            for edge in face.ring[1..].windows(2) {
                let b = self.points[edge[0]] - origin;
                let c = self.points[edge[1]] - origin;
                let signed = a.dot(b.cross(c));
                sum += signed;
                moment += (a + b + c) * signed;
            }
        }
        if !sum.is_finite() || sum <= 0. {
            return Err(Precision);
        }
        Ok((sum / 6., origin + moment / (4. * sum)))
    }

    /// Retain the half-space normal · (point - plane) <= 0.
    pub fn clip(
        &mut self,
        plane: DVec3,
        normal: DVec3,
        neighbor: usize,
    ) -> Result<(), FractureError> {
        let mut distances: Vec<_> = self
            .points
            .iter()
            .map(|&p| {
                let d = normal.dot(p - plane);
                if d.abs() < 1e-12 { 0. } else { d }
            })
            .collect();
        if distances.iter().all(|&d| d <= 0.) {
            return Ok(());
        }
        if distances.iter().all(|&d| d >= 0.) {
            return Err(Precision);
        }
        let mut crossings = HashMap::new();
        let mut border = HashMap::new();
        let mut retained = Vec::with_capacity(self.faces.len() + 1);
        for mut face in self.faces.drain(..) {
            let mut polygon = Vec::with_capacity(face.ring.len() + 1);
            let mut prev = *face.ring.last().unwrap();
            for &cur in &face.ring {
                let (a, b) = (distances[prev], distances[cur]);
                if (a < 0. && b > 0.) || (a > 0. && b < 0.) {
                    let key = (prev.min(cur), prev.max(cur));
                    let index = *crossings.entry(key).or_insert_with(|| {
                        self.points
                            .push(self.points[prev].lerp(self.points[cur], a / (a - b)));
                        distances.push(0.);
                        self.points.len() - 1
                    });
                    polygon.push(index);
                }
                if b <= 0. {
                    polygon.push(cur);
                }
                prev = cur;
            }
            if polygon.len() < 3 {
                continue;
            }
            // Reverse each exposed edge for the new cap. Following the
            // directed boundary also retains collinear seam vertices.
            let mut prev = *polygon.last().unwrap();
            for &cur in &polygon {
                if distances[prev] == 0.
                    && distances[cur] == 0.
                    && border.insert(cur, prev).is_some()
                {
                    return Err(Precision);
                }
                prev = cur;
            }
            face.ring = polygon;
            retained.push(face);
        }
        if border.len() < 3 {
            return Err(Precision);
        }
        let start = *border.keys().min().ok_or(Precision)?;
        let mut ring = Vec::with_capacity(border.len());
        let mut cur = start;
        loop {
            ring.push(cur);
            cur = border.remove(&cur).ok_or(Precision)?;
            if cur == start {
                break;
            }
        }
        if !border.is_empty() {
            return Err(Precision);
        }
        retained.push(Face {
            ring,
            normal,
            surface: Surface::Cut { neighbor },
        });
        self.faces = retained;
        self.compact();
        Ok(())
    }

    fn compact(&mut self) {
        let mut indices = vec![None; self.points.len()];
        let mut used = Vec::new();
        for face in &mut self.faces {
            for i in &mut face.ring {
                *i = *indices[*i].get_or_insert_with(|| {
                    used.push(self.points[*i]);
                    used.len() - 1
                });
            }
        }
        self.points = used;
    }
}

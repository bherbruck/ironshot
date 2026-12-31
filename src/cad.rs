//! Conversion at the boundary between double-precision CAD data and the preview.
//!
//! Share one origin across meshes in the same coordinate space. Subtracting it
//! before narrowing to f32 preserves local detail far from the model origin.
//! Distances remain in millimetres.

use crate::{Mesh, MeshError};
use glam::{DVec3, Mat4, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CadSpace {
    /// A reference point near the assembly, in the source coordinate system.
    pub origin: DVec3,
    pub up: UpAxis,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpAxis {
    Y,
    Z,
}

impl UpAxis {
    /// Rotation from the source basis into the renderer's Y-up basis.
    pub fn matrix(self) -> Mat4 {
        match self {
            Self::Y => Mat4::IDENTITY,
            Self::Z => Mat4::from_cols(glam::Vec4::X, -glam::Vec4::Z, glam::Vec4::Y, glam::Vec4::W),
        }
    }
}

impl CadSpace {
    pub fn point(self, p: DVec3) -> Vec3 {
        self.vector(p - self.origin)
    }

    pub fn vector(self, v: DVec3) -> Vec3 {
        match self.up {
            UpAxis::Y => v.as_vec3(),
            UpAxis::Z => DVec3::new(v.x, v.z, -v.y).as_vec3(),
        }
    }

    /// Convert a picked display point back into source coordinates.
    pub fn model_point(self, v: Vec3) -> DVec3 {
        self.origin
            + match self.up {
                UpAxis::Y => v.as_dvec3(),
                UpAxis::Z => Vec3::new(v.x, -v.z, v.y).as_dvec3(),
            }
    }

    /// Convert display buffers once. Empty normals select flat shading.
    /// Empty face labels select zero-based triangle indices.
    pub fn mesh(
        self,
        positions: impl IntoIterator<Item = [f64; 3]>,
        normals: impl IntoIterator<Item = [f64; 3]>,
        triangles: &[[u32; 3]],
        faces: &[u32],
    ) -> Result<Mesh, MeshError> {
        let positions = positions
            .into_iter()
            .map(|p| self.point(DVec3::from_array(p)))
            .collect();
        let mut mesh = Mesh::new(positions, triangles.to_vec())?;
        let normals: Vec<_> = normals
            .into_iter()
            .map(|n| self.vector(DVec3::from_array(n)))
            .collect();
        if !normals.is_empty() {
            mesh = mesh.with_normals(normals)?
        }
        if !faces.is_empty() {
            mesh = mesh.with_faces(faces.to_vec())?
        }
        Ok(mesh)
    }
}

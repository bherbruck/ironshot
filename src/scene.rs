use crate::{Lighting, Material, texture::TextureSet};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use std::sync::Arc;
use thiserror::Error;

/// An immutable indexed triangle mesh. Winding is counterclockwise, Y is up.
#[derive(Clone, Debug)]
pub struct Mesh {
    positions: Vec<Vec3>,
    indices: Vec<[u32; 3]>,
    normals: Option<Vec<Vec3>>,
    uvs: Option<Vec<Vec2>>,
    tangents: Option<Vec<Vec4>>,
    faces: Option<Vec<u32>>,
    min: Vec3,
    max: Vec3,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum MeshError {
    #[error("a mesh needs vertices and triangles")]
    Empty,
    #[error("expected one face label per triangle")]
    FaceCount,
    #[error("position {0} is not finite")]
    Position(usize),
    #[error("triangle {0} references a missing vertex")]
    Index(usize),
    #[error("expected one normal per position")]
    NormalCount,
    #[error("normal {0} is zero or not finite")]
    Normal(usize),
    #[error("expected one finite UV coordinate per position")]
    Uvs,
    #[error("expected one finite tangent with handedness +1 or -1 per position")]
    Tangents,
}

impl Mesh {
    /// Use face normals until vertex normals are supplied.
    pub fn new(positions: Vec<Vec3>, indices: Vec<[u32; 3]>) -> Result<Self, MeshError> {
        if positions.is_empty() || indices.is_empty() {
            return Err(MeshError::Empty);
        }
        if indices.len() > u32::MAX as usize {
            return Err(MeshError::FaceCount);
        }
        let (mut min, mut max) = (positions[0], positions[0]);
        for (i, &p) in positions.iter().enumerate() {
            if !p.is_finite() {
                return Err(MeshError::Position(i));
            }
            min = min.min(p);
            max = max.max(p);
        }
        for (i, triangle) in indices.iter().enumerate() {
            if triangle.iter().any(|&j| j as usize >= positions.len()) {
                return Err(MeshError::Index(i));
            }
        }
        Ok(Self {
            positions,
            indices,
            normals: None,
            uvs: None,
            tangents: None,
            faces: None,
            min,
            max,
        })
    }

    /// Move the local origin to a pivot while retaining all face and vertex attributes.
    /// Postmultiply the instance transform by `Mat4::from_translation(pivot)`
    /// to keep the original placement before animating a rotation about the pivot.
    pub fn with_origin(mut self, pivot: Vec3) -> Result<Self, MeshError> {
        for (index, p) in self.positions.iter_mut().enumerate() {
            *p -= pivot;
            if !p.is_finite() {
                return Err(MeshError::Position(index));
            }
        }
        self.min -= pivot;
        self.max -= pivot;
        Ok(self)
    }

    /// Supply the source CAD face label of each triangle. Labels may repeat.
    pub fn with_faces(mut self, faces: Vec<u32>) -> Result<Self, MeshError> {
        if faces.len() != self.indices.len() {
            return Err(MeshError::FaceCount);
        }
        self.faces = Some(faces);
        Ok(self)
    }

    /// Authored CAD face IDs in triangle order. Implicit triangle IDs have no labels.
    pub fn face_labels(&self) -> Option<&[u32]> {
        self.faces.as_deref()
    }

    pub(crate) fn face(&self, triangle: usize) -> u32 {
        self.faces
            .as_ref()
            .map_or(triangle as u32, |faces| faces[triangle])
    }

    pub fn with_normals(mut self, mut normals: Vec<Vec3>) -> Result<Self, MeshError> {
        if normals.len() != self.positions.len() {
            return Err(MeshError::NormalCount);
        }
        for (i, normal) in normals.iter_mut().enumerate() {
            *normal = normal.try_normalize().ok_or(MeshError::Normal(i))?;
        }
        self.normals = Some(normals);
        Ok(self)
    }
    pub fn positions(&self) -> &[Vec3] {
        &self.positions
    }
    pub fn indices(&self) -> &[[u32; 3]] {
        &self.indices
    }
    pub fn normals(&self) -> Option<&[Vec3]> {
        self.normals.as_deref()
    }
    /// Top-left texture origin. UVs outside the unit square follow each map's wrap mode.
    pub fn with_uvs(mut self, uvs: Vec<Vec2>) -> Result<Self, MeshError> {
        if uvs.len() != self.positions.len() || uvs.iter().any(|uv| !uv.is_finite()) {
            return Err(MeshError::Uvs);
        }
        self.uvs = Some(uvs);
        Ok(self)
    }
    pub fn uvs(&self) -> Option<&[Vec2]> {
        self.uvs.as_deref()
    }
    /// Tangents use glTF's convention, xyz direction and w handedness.
    /// Normal maps without this attribute derive a basis from the triangle UVs.
    pub fn with_tangents(mut self, tangents: Vec<Vec4>) -> Result<Self, MeshError> {
        if tangents.len() != self.positions.len()
            || tangents
                .iter()
                .any(|t| t.w.abs() != 1.0 || t.truncate().try_normalize().is_none())
        {
            return Err(MeshError::Tangents);
        }
        self.tangents = Some(tangents);
        Ok(self)
    }
    pub fn tangents(&self) -> Option<&[Vec4]> {
        self.tangents.as_deref()
    }
    pub fn bounds(&self) -> (Vec3, Vec3) {
        (self.min, self.max)
    }
}

/// Local scale, then rotation, then world translation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Transform {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };
    pub fn matrix(self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[derive(Clone, Debug)]
pub struct Instance {
    pub mesh: Arc<Mesh>,
    pub transform: Mat4,
    pub material: Material,
    /// Optional shared PBR maps. The scalar material remains editable per instance.
    pub textures: Option<Arc<TextureSet>>,
    /// Stable picking key. Zero is reserved for the background.
    pub id: u32,
    pub visible: bool,
}

impl Instance {
    pub fn new(mesh: impl Into<Arc<Mesh>>, material: Material) -> Self {
        Self {
            mesh: mesh.into(),
            material,
            textures: None,
            transform: Mat4::IDENTITY,
            id: 0,
            visible: true,
        }
    }
    #[must_use]
    pub fn with_transform(mut self, transform: Mat4) -> Self {
        self.transform = transform;
        self
    }
    #[must_use]
    pub fn with_textures(mut self, textures: impl Into<Arc<TextureSet>>) -> Self {
        self.textures = Some(textures.into());
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub instances: Vec<Instance>,
    pub lighting: Lighting,
    next_id: u32,
}

impl Scene {
    /// Assign a unique key that survives removals and reordering.
    pub fn push(&mut self, mut instance: Instance) -> u32 {
        self.next_id = self.next_id.checked_add(1).expect("exhausted instance IDs");
        instance.id = self.next_id;
        self.instances.push(instance);
        self.next_id
    }

    /// A conservative world-space box over the visible mesh bounds, in O(instances).
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        for object in self.instances.iter().filter(|i| i.visible) {
            let (lo, hi) = object.mesh.bounds();
            let m = object.transform;
            let center = m.transform_point3(lo * 0.5 + hi * 0.5);
            let radius = m.abs().transform_vector3(hi * 0.5 - lo * 0.5);
            min = min.min(center - radius);
            max = max.max(center + radius);
        }
        min.cmple(max).all().then_some((min, max))
    }

    pub fn validate(&self) -> Result<(), SceneError> {
        if !self.lighting.is_valid() {
            return Err(SceneError::Lighting);
        }
        let mut ids = std::collections::HashSet::with_capacity(self.instances.len());
        for object in &self.instances {
            let id = object.id;
            if id == 0 || !ids.insert(id) {
                return Err(SceneError::Id(id));
            }
            if !object.material.is_valid() {
                return Err(SceneError::Material(id));
            }
            if let Some(maps) = object.textures.as_deref()
                && (!maps.is_valid() || (!maps.is_empty() && object.mesh.uvs().is_none()))
            {
                return Err(SceneError::Textures(id));
            }
            let m = object.transform;
            if !m.is_finite()
                || m.row(3) != Vec4::W
                || m.determinant() == 0.0
                || !m.inverse().is_finite()
            {
                return Err(SceneError::Transform(id));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SceneError {
    #[error("invalid lighting parameters")]
    Lighting,
    #[error("reserved or duplicate picking ID {0}")]
    Id(u32),
    #[error("invalid material on instance {0}")]
    Material(u32),
    #[error("instance {0} needs finite texture transforms, normal scale and UV coordinates")]
    Textures(u32),
    #[error("instance {0} needs a finite invertible affine transform")]
    Transform(u32),
}

//! Tightly packed little-endian streams with four-byte aligned views.
use super::ExportError;
use crate::Mesh;
use glam::{Mat3, Mat4, Vec3};
use serde_json::{Value, json};

const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;
const FLOAT: u32 = 5126;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_INT: u32 = 5125;

#[derive(Default)]
pub(super) struct Buffers {
    pub bytes: Vec<u8>,
    pub views: Vec<Value>,
    pub accessors: Vec<Value>,
}

impl Buffers {
    fn view(&mut self, length: usize, target: Option<u32>) -> Result<usize, ExportError> {
        let offset = self
            .bytes
            .len()
            .checked_next_multiple_of(4)
            .ok_or(ExportError::TooLarge)?;
        let end = offset
            .checked_add(length)
            .filter(|&n| n <= u32::MAX as usize)
            .ok_or(ExportError::TooLarge)?;
        self.bytes
            .try_reserve(end - self.bytes.len())
            .map_err(|_| ExportError::TooLarge)?;
        self.bytes.resize(offset, 0);
        let mut record = json!({"buffer":0,"byteOffset":offset,"byteLength":length});
        if let Some(target) = target {
            record["target"] = json!(target);
        }
        self.views.push(record);
        Ok(self.views.len() - 1)
    }

    pub fn image(&mut self, bytes: &[u8]) -> Result<usize, ExportError> {
        let view = self.view(bytes.len(), None)?;
        self.bytes.extend_from_slice(bytes);
        Ok(view)
    }

    pub(super) fn track<const N: usize>(
        &mut self,
        values: impl ExactSizeIterator<Item = [f32; N]>,
    ) -> Result<usize, ExportError> {
        let id = self.floats(values, 0)?;
        self.views
            .last_mut()
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("target");
        if N == 1 {
            self.accessors[id]["type"] = json!("SCALAR");
        }
        Ok(id)
    }

    fn floats<const N: usize>(
        &mut self,
        values: impl ExactSizeIterator<Item = [f32; N]>,
        part: u32,
    ) -> Result<usize, ExportError> {
        let count = values.len();
        let length = count.checked_mul(N * 4).ok_or(ExportError::TooLarge)?;
        let view = self.view(length, Some(ARRAY_BUFFER))?;
        for values in values {
            for v in values {
                if !v.is_finite() {
                    return Err(ExportError::Transform(part));
                }
                self.bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        self.accessors.push(
            json!({"bufferView":view,"componentType":FLOAT,"type":format!("VEC{N}"),"count":count}),
        );
        Ok(self.accessors.len() - 1)
    }

    fn indices(&mut self, mesh: &Mesh, reverse: bool) -> Result<usize, ExportError> {
        // The maximum representable integer is reserved for primitive restart.
        let short = mesh.positions().len() <= u16::MAX as usize;
        let count = mesh
            .indices()
            .len()
            .checked_mul(3)
            .ok_or(ExportError::TooLarge)?;
        let length = count
            .checked_mul(if short { 2 } else { 4 })
            .ok_or(ExportError::TooLarge)?;
        let view = self.view(length, Some(ELEMENT_ARRAY_BUFFER))?;
        for mut triangle in mesh.indices().iter().copied() {
            if reverse {
                triangle.swap(1, 2);
            }
            for i in triangle {
                if short {
                    self.bytes.extend_from_slice(&(i as u16).to_le_bytes())
                } else {
                    self.bytes.extend_from_slice(&i.to_le_bytes())
                }
            }
        }
        let component = if short { UNSIGNED_SHORT } else { UNSIGNED_INT };
        self.accessors.push(
            json!({"bufferView":view,"componentType":component,"type":"SCALAR","count":count}),
        );
        Ok(self.accessors.len() - 1)
    }
}

impl Buffers {
    pub fn primitive(
        &mut self,
        mesh: &Mesh,
        bake: Option<Mat4>,
        part: u32,
    ) -> Result<Value, ExportError> {
        let reflected = bake.is_some_and(|m| m.determinant() < 0.);
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let position = self.floats(
            mesh.positions().iter().map(|&p| {
                let p = bake.map_or(p, |m| m.transform_point3(p));
                min = min.min(p);
                max = max.max(p);
                p.to_array()
            }),
            part,
        )?;
        self.accessors[position]["min"] = json!(min.to_array());
        self.accessors[position]["max"] = json!(max.to_array());
        let mut attrs = json!({"POSITION":position});
        if let Some(normals) = mesh.normals() {
            let inverse = bake.map(|m| Mat3::from_mat4(m).inverse().transpose());
            attrs["NORMAL"] = json!(
                self.floats(
                    normals
                        .iter()
                        .map(|&n| { inverse.map_or(n, |m| (m * n).normalize()).to_array() }),
                    part
                )?
            );
            if let Some(tangents) = mesh.tangents() {
                attrs["TANGENT"] = json!(self.floats(
                    tangents.iter().map(|&t| {
                        let tangent =
                            bake.map_or(t.truncate(), |m| m.transform_vector3(t.truncate()));
                        let sign = if reflected { -t.w } else { t.w };
                        tangent.normalize().extend(sign).to_array()
                    }),
                    part
                )?);
            }
        }
        if let Some(uvs) = mesh.uvs() {
            attrs["TEXCOORD_0"] = json!(self.floats(uvs.iter().map(|p| p.to_array()), part)?);
        }
        let indices = self.indices(mesh, reflected)?;
        let mut primitive = json!({"attributes":attrs,"indices":indices});
        // Keep authored CAD labels separate from indexed vertex attributes.
        if (0..mesh.indices().len()).any(|i| mesh.face(i) != i as u32) {
            primitive["extras"] = json!({"faceIds":(0..mesh.indices().len()).map(|i|mesh.face(i)).collect::<Vec<_>>()});
        }
        Ok(primitive)
    }
}

//! Little-endian worker protocol. Definitions precede references. Decode
//! one face at a time to avoid buffering a second copy of the tessellation.
use super::{CadSpace, DMat4, DVec3, Read, Scene, StepError, StepModel, StepPart};
use crate::{Instance, Material, Mesh, shading::AlphaMode};
use StepError::Invalid;
use glam::{DVec4, Vec3};
use std::sync::Arc;

struct Definition {
    mesh: Arc<Mesh>,
    anchor: DVec3,
}

struct Stream<R> {
    reader: R,
    vertices: usize,
    triangles: usize,
    faces: usize,
    strings: usize,
}

fn charge(limit: &mut usize, n: usize) -> Result<(), StepError> {
    *limit = limit
        .checked_sub(n)
        .ok_or(Invalid("assembly exceeds resource limits"))?;
    Ok(())
}

impl<R: Read> Stream<R> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], StepError> {
        let mut value = [0u8; N];
        self.reader.read_exact(&mut value)?;
        Ok(value)
    }

    fn u32(&mut self) -> Result<u32, StepError> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }

    fn f64(&mut self) -> Result<f64, StepError> {
        Ok(f64::from_le_bytes(self.bytes()?))
    }

    fn f32(&mut self) -> Result<f32, StepError> {
        Ok(f32::from_le_bytes(self.bytes()?))
    }

    fn text(&mut self) -> Result<String, StepError> {
        let n = self.u32()? as usize;
        if n > 65536 {
            return Err(Invalid("product name too long"));
        }
        charge(&mut self.strings, n + size_of::<String>())?;
        let mut bytes = vec![0; n];
        self.reader.read_exact(&mut bytes)?;
        String::from_utf8(bytes).map_err(|_| Invalid("invalid UTF-8 product name"))
    }

    fn definition(&mut self, space: CadSpace) -> Result<Definition, StepError> {
        let faces = self.u32()? as usize;
        charge(&mut self.faces, faces)?;
        let mut points = Vec::new();
        let mut normals = Vec::new();
        let mut indices = Vec::new();
        let mut labels = Vec::new();
        let mut anchor = None;
        for _ in 0..faces {
            let id = self.u32()?;
            let vertices = self.u32()? as usize;
            let triangles = self.u32()? as usize;
            if vertices < 3 || triangles == 0 {
                return Err(Invalid("empty tessellated face"));
            }
            charge(&mut self.vertices, vertices)?;
            charge(&mut self.triangles, triangles)?;
            let offset = points.len() as u32;
            for _ in 0..vertices {
                let point = DVec3::new(self.f64()?, self.f64()?, self.f64()?);
                let normal = DVec3::new(self.f32()? as f64, self.f32()? as f64, self.f32()? as f64);
                // Subtract a local anchor before narrowing, including for
                // single solids far from the source coordinate origin.
                points.push(space.vector(point - *anchor.get_or_insert(point)));
                normals.push(space.vector(normal));
            }
            for _ in 0..triangles {
                let tri = [self.u32()?, self.u32()?, self.u32()?];
                if tri.iter().any(|&i| i as usize >= vertices) {
                    return Err(Invalid("face triangle index out of range"));
                }
                indices.push(tri.map(|i| i + offset));
                labels.push(id);
            }
        }
        let mesh = Mesh::new(points, indices)?
            .with_normals(normals)?
            .with_faces(labels)?;
        Ok(Definition {
            mesh: Arc::new(mesh),
            anchor: anchor.ok_or(Invalid("empty definition"))?,
        })
    }

    fn occurrence(
        &mut self,
        space: CadSpace,
        definitions: &[Definition],
        model: &mut StepModel,
    ) -> Result<(), StepError> {
        let definition = self.u32()?;
        let asset = definitions
            .get(definition as usize)
            .ok_or(Invalid("missing mesh definition"))?;
        let mut row = || {
            Ok::<_, StepError>(DVec4::new(
                self.f64()?,
                self.f64()?,
                self.f64()?,
                self.f64()?,
            ))
        };
        let placement = DMat4::from_cols(row()?, row()?, row()?, DVec4::W).transpose();
        if !placement.is_finite() {
            return Err(Invalid("non-finite assembly placement"));
        }
        let rgba = [self.f32()?, self.f32()?, self.f32()?, self.f32()?];
        let color = (rgba != [0., 0., 0., -1.]).then_some(rgba);
        let name = self.text()?;
        let depth = self.u32()?;
        if !(1..=128).contains(&depth) {
            return Err(Invalid("invalid assembly depth"));
        }
        let path = (0..depth).map(|_| self.text()).collect::<Result<_, _>>()?;
        let mut material = Material::default();
        if let Some([r, g, b, a]) = color {
            if rgba.iter().any(|v| !(0.0..=1.0).contains(v)) {
                return Err(Invalid("invalid part color"));
            }
            material.albedo = Vec3::new(r, g, b);
            material.opacity = a;
            if a < 1. {
                material.alpha_mode = AlphaMode::Blend;
            }
        }
        // Placement is in the original double-precision CAD basis. Translate
        // the local anchor in f64 and then rotate into the renderer's basis.
        let basis = space.up.matrix().as_dmat4();
        let mut world = basis * placement * basis.transpose();
        let origin = placement.transform_point3(asset.anchor);
        world.w_axis = basis.transform_vector3(origin - space.origin).extend(1.);
        let id = model
            .scene
            .push(Instance::new(asset.mesh.clone(), material).with_transform(world.as_mat4()));
        model.parts.push(StepPart {
            id,
            definition,
            name,
            path,
            placement,
            product_origin: basis.transform_vector3(-asset.anchor),
            color,
        });
        Ok(())
    }
}

pub(super) fn decode(reader: impl Read, space: CadSpace) -> Result<StepModel, StepError> {
    let mut stream = Stream {
        reader,
        vertices: 8_000_000,
        triangles: 16_000_000,
        faces: 1_000_000,
        strings: 16 << 20,
    };
    if &stream.bytes::<8>()? != b"ISSTEP01" {
        return Err(Invalid("invalid worker header"));
    }
    let mut definitions = Vec::new();
    let mut model = StepModel {
        scene: Scene::default(),
        parts: Vec::new(),
    };
    loop {
        match stream.bytes::<1>()?[0] {
            b'M' if definitions.len() < 65_536 => definitions.push(stream.definition(space)?),
            b'P' if model.parts.len() < 65_536 => {
                stream.occurrence(space, &definitions, &mut model)?
            }
            b'E' => break,
            _ => return Err(Invalid("unknown record or too many parts")),
        }
    }
    if model.parts.is_empty() {
        return Err(Invalid("no visible tessellated geometry"));
    }
    if stream.reader.read(&mut [0])? != 0 {
        return Err(Invalid("trailing worker data"));
    }
    model.scene.validate()?;
    if !model
        .scene
        .bounds()
        .is_some_and(|(lo, hi)| lo.is_finite() && hi.is_finite())
    {
        return Err(Invalid("assembly outside finite rendering range"));
    }
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::step::StepOptions;

    fn stream() -> Vec<u8> {
        let mut bytes = b"ISSTEP01M".to_vec();
        for value in [1u32, 42, 3, 1] {
            bytes.extend(value.to_le_bytes());
        }
        for p in [DVec3::ZERO, DVec3::X, DVec3::Y] {
            let xyz = p * 0.125 + DVec3::splat(1e10);
            bytes.extend(xyz.to_array().into_iter().flat_map(f64::to_le_bytes));
            bytes.extend(Vec3::Z.to_array().into_iter().flat_map(f32::to_le_bytes));
        }
        bytes.extend([0u32, 1, 2].into_iter().flat_map(u32::to_le_bytes));
        for z in [1., -1.] {
            bytes.push(b'P');
            bytes.extend(0u32.to_le_bytes());
            bytes.extend(
                [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., z]
                    .into_iter()
                    .flat_map(f64::to_le_bytes),
            );
            bytes.extend([0.1, 0.4, 0.7, 0.8].into_iter().flat_map(f32::to_le_bytes));
            bytes.extend(3u32.to_le_bytes());
            bytes.extend(b"Tab");
            bytes.extend(1u32.to_le_bytes());
            bytes.extend(4u32.to_le_bytes());
            bytes.extend(b"Root");
        }
        bytes.push(b'E');
        bytes
    }

    #[test]
    fn rebasing_preserves_submillimetre_detail_and_reuses_meshes() {
        let mut space = StepOptions::default().space;
        space.origin = DVec3::splat(1e10);
        let model = decode(stream().as_slice(), space).unwrap();
        let a = &model.scene.instances[0];
        let b = &model.scene.instances[1];
        assert!(Arc::ptr_eq(&a.mesh, &b.mesh));
        assert_eq!(a.mesh.face_labels().unwrap(), [42]);
        assert_eq!(a.mesh.normals().unwrap(), [Vec3::Y; 3]);
        assert_eq!(a.material.alpha_mode, AlphaMode::Blend);
        assert_eq!(a.material.opacity, 0.8);
        assert_eq!(model.parts[0].path, ["Root"]);
        assert_eq!(model.parts[1].name, "Tab");
        assert_eq!(
            model.scene.bounds().unwrap(),
            (Vec3::new(0., -1., -0.125), Vec3::new(0.125, 1., 0.))
        );
    }

    #[test]
    fn malformed_records_cannot_escape_their_face_or_definition() {
        let space = StepOptions::default().space;
        let bytes = stream();
        for n in 0..bytes.len() {
            assert!(decode(&bytes[..n], space).is_err());
        }
        // Header, face count, label, vertex and triangle counts, 3 nodes.
        let triangle = 9 + 4 * 4 + 3 * 36;
        for offset in [9, 17, 21, triangle, triangle + 12 + 1] {
            let mut data = bytes.clone();
            data[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            assert!(matches!(decode(data.as_slice(), space), Err(Invalid(_))));
        }
        let mut data = bytes;
        data[25..33].copy_from_slice(&f64::NAN.to_le_bytes());
        assert!(matches!(
            decode(data.as_slice(), space),
            Err(StepError::Mesh(_))
        ));
    }
}

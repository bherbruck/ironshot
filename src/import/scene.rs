use super::{
    ImportError::{self, Invalid},
    Instance, Material, Mesh, Scene, buffers,
};
use glam::{Mat4, Vec3, Vec4};
use gltf::{
    Accessor, Gltf, Primitive, Semantic,
    accessor::{DataType, Dimensions},
    mesh::Mode,
};
use std::{
    collections::{HashMap, VecDeque, hash_map::Entry},
    sync::Arc,
};

/// Breadth-first order keeps IDs stable and avoids recursion on deep assemblies.
pub(super) fn import(
    gltf: Gltf,
    external: impl FnMut(&str, usize) -> Result<Vec<u8>, ImportError>,
) -> Result<Scene, ImportError> {
    let Gltf { document, blob } = gltf;
    if document.as_json().asset.version != "2.0" {
        return Err(Invalid("expected glTF 2.0"));
    }
    let scene = document
        .default_scene()
        .or_else(|| document.scenes().next())
        .ok_or(Invalid("glTF has no scene"))?;
    let buffers = buffers::resolve(&document, blob, external)?;
    let mut queue: VecDeque<_> = scene.nodes().map(|n| (n, Mat4::IDENTITY)).collect();
    let mut visited = vec![false; document.nodes().len()];
    let mut out = Scene::default();
    let mut meshes = HashMap::new();
    while let Some((node, parent)) = queue.pop_front() {
        if std::mem::replace(&mut visited[node.index()], true) {
            return Err(Invalid("repeated glTF node or cycle"));
        }
        if node.skin().is_some() {
            return Err(Invalid("skinned meshes require a joint palette"));
        }
        let raw = &document.as_json().nodes[node.index()];
        if raw.matrix.is_some()
            && (raw.translation.is_some() || raw.rotation.is_some() || raw.scale.is_some())
        {
            return Err(Invalid("glTF node mixes matrix and TRS transforms"));
        }
        let local = node.transform();
        if let gltf::scene::Transform::Decomposed { rotation, .. } = &local
            && (Vec4::from_array(*rotation).length_squared() - 1.).abs() > 0.001
        {
            return Err(Invalid("non-unit glTF quaternion"));
        }
        let world = parent * Mat4::from_cols_array_2d(&local.matrix());
        let det = world.determinant();
        if !world.is_finite() || world.row(3) != Vec4::W || !det.is_finite() || det.abs() < 1.0e-12
        {
            return Err(Invalid("invalid glTF transform"));
        }
        queue.extend(node.children().map(|child| (child, world)));
        let Some(mesh) = node.mesh() else { continue };
        for primitive in mesh.primitives() {
            if primitive.mode() != Mode::Triangles {
                return Err(Invalid("glTF requires triangle lists"));
            }
            let positions = primitive
                .get(&Semantic::Positions)
                .ok_or(Invalid("missing glTF positions"))?;
            let normals = primitive.get(&Semantic::Normals);
            // Blender can emit separate meshes that differ only by material.
            let key = (
                positions.index(),
                normals.as_ref().map(Accessor::index),
                primitive.indices().map(|a| a.index()),
            );
            let geometry = match meshes.entry(key) {
                Entry::Occupied(slot) => Arc::clone(slot.get()),
                Entry::Vacant(slot) => Arc::clone(
                    slot.insert(Arc::new(decode(&primitive, positions, normals, &buffers)?)),
                ),
            };
            let mat = primitive.material();
            let pbr = mat.pbr_metallic_roughness();
            let [r, g, b, _] = pbr.base_color_factor();
            let material = Material {
                albedo: Vec3::new(r, g, b),
                metallic: pbr.metallic_factor(),
                roughness: pbr.roughness_factor(),
                emission: Vec3::from_array(mat.emissive_factor()),
                ..Default::default()
            };
            if !material.is_valid() {
                return Err(Invalid("invalid glTF material factors"));
            }
            out.push(Instance::new(geometry, material).with_transform(world));
        }
    }
    if out.instances.is_empty() {
        return Err(Invalid("glTF scene contains no triangles"));
    }
    Ok(out)
}

// gltf's typed readers rely on the caller to check component types, counts,
// strides and bounds before computing offsets.
fn stream(a: &Accessor<'_>, index: bool) -> Result<(), ImportError> {
    let view = a.view().ok_or(Invalid("missing glTF buffer view"))?;
    let valid = if index {
        a.dimensions() == Dimensions::Scalar
            && matches!(a.data_type(), DataType::U8 | DataType::U16 | DataType::U32)
            && view.stride().is_none()
    } else {
        a.dimensions() == Dimensions::Vec3 && a.data_type() == DataType::F32
    };
    if !valid || a.normalized() || a.sparse().is_some() || !(1..=16_777_216).contains(&a.count()) {
        return Err(Invalid("invalid or sparse glTF accessor"));
    }
    let width = a.size();
    let stride = view.stride().unwrap_or(width);
    let unit = a.data_type().size();
    if !(width..=252).contains(&stride)
        || !stride.is_multiple_of(unit)
        || !a.offset().is_multiple_of(unit)
        || !view.offset().is_multiple_of(unit)
        || view
            .offset()
            .checked_add(view.length())
            .is_none_or(|end| end > view.buffer().length())
        || a.offset()
            .checked_add((a.count() - 1) * stride + width)
            .is_none_or(|end| end > view.length())
    {
        return Err(Invalid("misaligned or out-of-bounds glTF accessor"));
    }
    Ok(())
}

fn decode(
    primitive: &Primitive<'_>,
    positions: Accessor<'_>,
    normals: Option<Accessor<'_>>,
    buffers: &[Vec<u8>],
) -> Result<Mesh, ImportError> {
    stream(&positions, false)?;
    if let Some(n) = &normals {
        stream(n, false)?;
    }
    let reader = primitive.reader(|b| Some(buffers[b.index()].as_slice()));
    let points = reader
        .read_positions()
        .ok_or(Invalid("missing glTF positions"))?
        .map(Vec3::from_array)
        .collect();
    let faces = if let Some(indices) = primitive.indices() {
        stream(&indices, true)?;
        triangles(
            reader
                .read_indices()
                .ok_or(Invalid("missing glTF indices"))?
                .into_u32(),
        )?
    } else {
        triangles(0..positions.count() as u32)?
    };
    let mut mesh = Mesh::new(points, faces)?;
    if normals.is_some() {
        let ns = reader
            .read_normals()
            .ok_or(Invalid("missing glTF normals"))?
            .map(Vec3::from_array)
            .collect();
        mesh = mesh.with_normals(ns)?;
    }
    Ok(mesh)
}

fn triangles(
    mut indices: impl ExactSizeIterator<Item = u32>,
) -> Result<Vec<[u32; 3]>, ImportError> {
    if !indices.len().is_multiple_of(3) {
        return Err(Invalid("incomplete glTF triangle"));
    }
    Ok((0..indices.len() / 3)
        .map(|_| std::array::from_fn(|_| indices.next().unwrap()))
        .collect())
}

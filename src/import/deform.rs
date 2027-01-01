//! Model-space morph deltas are applied before glTF joint skinning.
//! Bind geometry stays immutable even when seeking backwards.
use super::{
    ImportError::{self, Invalid},
    budget::Budget,
    scene,
    uv::Layout,
};
use crate::{Instance, Mesh};
use glam::{Mat3, Mat4, Vec3, Vec4};
use gltf::{
    Primitive, Semantic,
    accessor::{DataType, Dimensions},
};
use std::sync::Arc;
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(super) struct Deformation {
    base: Arc<Mesh>,
    layout: Option<Layout>,
    targets: Vec<Target>,
    rest: Vec<f32>,
    skin: Option<Skin>,
}

#[derive(Debug)]
struct Target {
    positions: Option<Vec<Vec3>>,
    normals: Option<Vec<Vec3>>,
    tangents: Option<Vec<Vec3>>,
}

#[derive(Debug)]
struct Skin {
    joints: Vec<usize>,
    inverse: Vec<Mat4>,
    sets: Vec<Vec<Influences>>,
}

#[derive(Debug)]
struct Influences {
    joints: [u16; 4],
    weights: [f32; 4],
}

impl Skin {
    fn read(
        primitive: &Primitive<'_>,
        skin: gltf::Skin<'_>,
        count: usize,
        buffers: &[Vec<u8>],
        budget: &mut Budget,
    ) -> Result<Self, ImportError> {
        let n = skin.joints().count();
        if !(1..=65536).contains(&n) {
            return Err(Invalid("invalid glTF skin joint count"));
        }
        budget.bytes(n, 144)?;
        let joints: Vec<_> = skin.joints().map(|j| j.index()).collect();
        let inverse = if let Some(a) = skin.inverse_bind_matrices() {
            scene::stream(&a, Dimensions::Mat4)?;
            if a.count() != n {
                return Err(Invalid("expected one inverse bind per glTF joint"));
            }
            let reader = skin.reader(|b| Some(buffers[b.index()].as_slice()));
            reader
                .read_inverse_bind_matrices()
                .ok_or(Invalid("invalid inverse binds"))?
                .map(|matrix| Mat4::from_cols_array_2d(&matrix))
                .collect()
        } else {
            vec![Mat4::IDENTITY; n]
        };
        if inverse.iter().any(|m| {
            !m.is_finite()
                || m.row(3) != Vec4::W
                || m.determinant() == 0.
                || !m.determinant().is_finite()
        }) {
            return Err(Invalid("invalid glTF inverse bind matrix"));
        }
        let mut set_count = 0;
        for (key, _) in primitive.attributes() {
            if let Semantic::Weights(i) | Semantic::Joints(i) = key {
                if i >= 8 {
                    return Err(Invalid(
                        "glTF skin supports up to eight sets of four influences",
                    ));
                }
                set_count = set_count.max(i + 1);
            }
        }
        if set_count == 0 {
            return Err(Invalid("glTF skin requires joint and weight attributes"));
        }
        let reader = primitive.reader(|b| Some(buffers[b.index()].as_slice()));
        let mut sets = Vec::new();
        for i in 0..set_count {
            let joint = primitive
                .get(&Semantic::Joints(i))
                .ok_or(Invalid("missing glTF joint indices"))?;
            let weight = primitive
                .get(&Semantic::Weights(i))
                .ok_or(Invalid("missing glTF skin weights"))?;
            for a in [&joint, &weight] {
                scene::check_layout(a, Dimensions::Vec4)?;
                if a.count() != count {
                    return Err(Invalid(
                        "glTF skin attribute count differs from vertex count",
                    ));
                }
            }
            let unsigned = |kind| matches!(kind, DataType::U8 | DataType::U16);
            if !unsigned(joint.data_type())
                || joint.normalized()
                || !(unsigned(weight.data_type()) && weight.normalized()
                    || weight.data_type() == DataType::F32 && !weight.normalized())
            {
                return Err(Invalid("invalid glTF skin attribute type"));
            }
            budget.bytes(count, size_of::<Influences>())?;
            let indices = reader
                .read_joints(i)
                .ok_or(Invalid("missing glTF joint data"))?
                .into_u16();
            let weights = reader
                .read_weights(i)
                .ok_or(Invalid("missing glTF weight data"))?
                .into_f32();
            let mut set = Vec::with_capacity(count);
            for (ids, w) in indices.zip(weights) {
                if ids.iter().any(|&j| usize::from(j) >= n)
                    || w.iter().any(|v| !v.is_finite() || *v < 0.)
                {
                    return Err(Invalid("invalid glTF skin influence"));
                }
                set.push(Influences {
                    joints: ids,
                    weights: w,
                });
            }
            sets.push(set);
        }
        for i in 0..count {
            let sum: f32 = sets.iter().flat_map(|set| set[i].weights).sum();
            if !sum.is_finite() || sum <= 0. {
                return Err(Invalid("glTF vertex has no usable skin weights"));
            }
            for set in &mut sets {
                set[i].weights = set[i].weights.map(|w| w / sum);
            }
        }
        Ok(Self {
            joints,
            inverse,
            sets,
        })
    }

    fn palette(&self, worlds: &[Mat4]) -> Result<Vec<Mat4>, ImportError> {
        self.joints
            .iter()
            .zip(&self.inverse)
            .map(|(&index, &bind)| {
                let world = worlds[index];
                if world == Mat4::ZERO {
                    return Err(Invalid(
                        "glTF joint is outside the selected scene or singular",
                    ));
                }
                Ok(world * bind)
            })
            .collect()
    }

    fn matrix(&self, vertex: usize, palette: &[Mat4]) -> Mat4 {
        let mut blend = Mat4::ZERO;
        for set in &self.sets {
            let item = &set[vertex];
            for (index, weight) in item.joints.into_iter().zip(item.weights) {
                if weight > 0. {
                    blend += palette[usize::from(index)] * weight;
                }
            }
        }
        blend
    }
}

// A sparse morph may omit the base view (implicitly zero). Validate both
// replacement streams before the glTF reader expands them to dense deltas.
fn check_delta(a: &gltf::Accessor<'_>, buffers: &[Vec<u8>]) -> Result<(), ImportError> {
    let Some(sparse) = a.sparse() else {
        return scene::stream(a, Dimensions::Vec3);
    };
    if a.dimensions() != Dimensions::Vec3 || a.normalized() || a.data_type() != DataType::F32 {
        return Err(Invalid(
            "glTF morph deltas must be floating point VEC3 values",
        ));
    }
    if a.view().is_some() {
        scene::check_extent(a)?;
    } else if a.offset() != 0 {
        return Err(Invalid("invalid glTF sparse base offset"));
    }
    let read = |view: gltf::buffer::View<'_>, offset: usize, element: usize, align: usize| {
        let invalid = Invalid("invalid glTF sparse buffer view");
        let length = sparse.count() * element;
        if view.stride().is_some()
            || !view.offset().is_multiple_of(align)
            || !offset.is_multiple_of(align)
            || offset + length > view.length()
        {
            return Err(invalid);
        }
        let start = view.offset() + offset;
        buffers[view.buffer().index()]
            .get(start..start + length)
            .ok_or(invalid)
    };
    let values = sparse.values();
    read(values.view(), values.offset(), 12, 4)?;
    let indices = sparse.indices();
    let size = indices.index_type().size();
    let bytes = read(indices.view(), indices.offset(), size, size)?;
    let mut previous = None;
    for chunk in bytes.chunks_exact(size) {
        let mut le = [0; 4];
        le[..size].copy_from_slice(chunk);
        let index = u32::from_le_bytes(le) as usize;
        if index >= a.count() || previous.is_some_and(|p| index <= p) {
            return Err(Invalid("invalid glTF sparse morph index"));
        }
        previous = Some(index);
    }
    Ok(())
}

impl Deformation {
    pub fn read(
        primitive: &Primitive<'_>,
        skin: Option<gltf::Skin<'_>>,
        rest: Option<&[f32]>,
        base: &Arc<Mesh>,
        buffers: &[Vec<u8>],
        budget: &mut Budget,
        layout: Option<Layout>,
    ) -> Result<Self, ImportError> {
        let count = base.positions().len();
        let n = primitive.morph_targets().len();
        if n > 1024 {
            return Err(Invalid("glTF mesh exceeds 1024 morph targets"));
        }
        // Reserve for the posed mesh and a simultaneous replacement during a seek.
        budget.bytes(count, 96)?;
        budget.bytes(base.indices().len(), 24)?;
        if layout.is_some() {
            budget.bytes(base.indices().len(), 2 * 3 * 52)?;
        }
        budget.bytes(n, 96)?;
        let mut read = |opt: Option<gltf::Accessor<'_>>| -> Result<Option<Vec<Vec3>>, ImportError> {
            let Some(a) = opt else { return Ok(None) };
            if a.count() != count {
                return Err(Invalid("glTF morph target has wrong vertex count"));
            }
            budget.bytes(count, size_of::<Vec3>())?;
            check_delta(&a, buffers)?;
            let values =
                gltf::accessor::Iter::<[f32; 3]>::new(a, |b| Some(buffers[b.index()].as_slice()))
                    .ok_or(Invalid("missing glTF morph target data"))?
                    .map(Vec3::from_array)
                    .collect::<Vec<_>>();
            if values.iter().any(|p| !p.is_finite()) {
                return Err(Invalid("non-finite glTF morph target"));
            }
            Ok(Some(values))
        };
        let mut targets = Vec::with_capacity(n);
        for target in primitive.morph_targets() {
            let positions = read(target.positions())?;
            let normals = read(target.normals())?;
            let tangents = read(target.tangents())?;
            if (positions.is_none() && normals.is_none() && tangents.is_none())
                || (normals.is_some() && base.normals().is_none())
                || (tangents.is_some() && base.tangents().is_none())
            {
                return Err(Invalid("glTF morph target needs matching base attributes"));
            }
            targets.push(Target {
                positions,
                normals,
                tangents,
            });
        }
        let skin = skin
            .map(|s| Skin::read(primitive, s, count, buffers, budget))
            .transpose()?;
        let rest = rest.map_or_else(|| vec![0.; n], <[f32]>::to_vec);
        Ok(Self {
            base: Arc::clone(base),
            layout,
            targets,
            rest,
            skin,
        })
    }

    pub fn skinned(&self) -> bool {
        self.skin.is_some()
    }

    pub fn apply(
        &self,
        part: &mut Instance,
        worlds: &[Mat4],
        weights: Option<&[f32]>,
    ) -> Result<(), ImportError> {
        let weights = weights.unwrap_or(&self.rest);
        if weights.len() != self.targets.len() || weights.iter().any(|v| !v.is_finite()) {
            return Err(Invalid("invalid glTF morph weights"));
        }
        let mut positions = self.base.positions().to_vec();
        let mut normals = self.base.normals().map(<[Vec3]>::to_vec);
        let mut tangents = self.base.tangents().map(<[Vec4]>::to_vec);
        for (target, &weight) in self.targets.iter().zip(weights) {
            if weight == 0. {
                continue;
            }
            if let Some(delta) = &target.positions {
                for (p, d) in positions.iter_mut().zip(delta) {
                    *p += weight * *d;
                }
            }
            if let (Some(n), Some(delta)) = (&mut normals, &target.normals) {
                for (v, d) in n.iter_mut().zip(delta) {
                    *v += weight * *d;
                }
            }
            if let (Some(t), Some(delta)) = (&mut tangents, &target.tangents) {
                for (v, d) in t.iter_mut().zip(delta) {
                    *v += weight * d.extend(0.);
                }
            }
        }
        let palette = self
            .skin
            .as_ref()
            .map(|skin| skin.palette(worlds))
            .transpose()?;
        for (i, p) in positions.iter_mut().enumerate() {
            let mut normal = normals.as_mut().map(|n| &mut n[i]);
            let mut tangent = tangents.as_mut().map(|t| &mut t[i]);
            if let (Some(skin), Some(matrices)) = (&self.skin, &palette) {
                let matrix = skin.matrix(i, matrices);
                let linear = Mat3::from_mat4(matrix);
                *p = linear * *p + matrix.w_axis.truncate();
                let det = linear.determinant();
                if let Some(n) = normal.as_deref_mut()
                    && det != 0.
                {
                    *n = linear.inverse().transpose() * *n;
                }
                if let Some(t) = tangent.as_deref_mut() {
                    *t = (linear * t.truncate()).extend(if det < 0. { -t.w } else { t.w });
                }
            }
            if let Some(t) = tangent {
                let mut d = t.truncate();
                if let Some(n) = normal {
                    let n = n.normalize_or_zero();
                    d -= n * d.dot(n);
                }
                *t = d.normalize_or_zero().extend(t.w);
            }
        }
        let mut result = Mesh::new(positions, self.base.indices().to_vec())?;
        if let Some(n) = normals {
            result = result.with_normals(n)?;
        }
        if let Some(t) = tangents {
            result = result.with_tangents(t)?;
        }
        if let Some(uv) = self.base.uvs() {
            result = result.with_uvs(uv.to_vec())?;
        }
        // Joint globals already include the skeleton's placement. glTF
        // excludes the mesh node's own transform from the skin equation.
        if self.skinned() {
            part.transform = Mat4::IDENTITY;
        }
        if let Some(layout) = self.layout {
            result = layout.expand(&result)?;
        }
        part.mesh = Arc::new(result);
        Ok(())
    }
}

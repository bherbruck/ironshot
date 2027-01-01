//! COLOR_0 is linear and multiplies the material's base factors and texture.
//! Collapse a uniform stream without allocating a per-vertex copy.
use super::{Budget, ImportError, Invalid, scene};
use glam::Vec4;
use gltf::{
    Primitive, Semantic,
    accessor::{DataType, Dimensions},
};

pub(super) enum Colors {
    Uniform(Vec4),
    Varying(Vec<Vec4>),
}

pub(super) fn read(
    primitive: &Primitive<'_>,
    count: usize,
    buffers: &[Vec<u8>],
    budget: &mut Budget,
) -> Result<Colors, ImportError> {
    let Some(a) = primitive.get(&Semantic::Colors(0)) else {
        return Ok(Colors::Uniform(Vec4::ONE));
    };
    if a.count() != count
        || !matches!(a.dimensions(), Dimensions::Vec3 | Dimensions::Vec4)
        || !matches!(
            (a.data_type(), a.normalized()),
            (DataType::F32, false) | (DataType::U8 | DataType::U16, true)
        )
    {
        return Err(Invalid("invalid glTF COLOR_0 accessor"));
    }
    scene::check_layout(&a, a.dimensions())?;
    let reader = primitive.reader(|b| Some(buffers[b.index()].as_slice()));
    let stream = reader
        .read_colors(0)
        .ok_or(Invalid("missing glTF COLOR_0"))?
        .into_rgba_f32();
    let mut first = Vec4::ONE;
    let mut values = Vec::new();
    for (i, rgba) in stream.enumerate() {
        let color = Vec4::from_array(rgba);
        if !color.is_finite() || color.min_element() < 0. || color.max_element() > 1. {
            return Err(Invalid("glTF COLOR_0 components must be in [0,1]"));
        }
        if i == 0 {
            first = color;
        }
        if color != first && values.is_empty() {
            budget.bytes(count, size_of::<Vec4>())?;
            values = Vec::with_capacity(count);
            values.resize(i, first);
        }
        if !values.is_empty() {
            values.push(color);
        }
    }
    if values.is_empty() {
        Ok(Colors::Uniform(first))
    } else {
        Ok(Colors::Varying(values))
    }
}

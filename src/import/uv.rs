//! Reduce per-map glTF UV selection to the renderer's single mesh channel.
//! Common affine relations preserve source images and sampler semantics.
//! Independent layouts need a new parameterization (see atlas).
mod atlas;
mod colors;

use super::{
    ImportError::{self, Invalid},
    Mesh,
    budget::Budget,
    images::Maps,
    scene,
};
use crate::texture::{TextureMap, TextureSet};
use glam::{Affine2, DMat2, Mat2, Vec2, Vec4};
use gltf::{Primitive, Semantic, accessor::Dimensions};
use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

pub(super) use atlas::Layout;

#[derive(Clone, Default)]
pub(super) struct SourceMaps {
    pub maps: Option<Arc<TextureSet>>,
    pub channels: Channels,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Channels {
    pub normal: Option<u32>,
    pub base: Option<u32>,
    pub metal: Option<u32>,
    pub emission: Option<u32>,
    pub transmission: Option<u32>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Base,
    Color,
    Data,
    Normal,
}

impl Channels {
    fn indices(self) -> impl Iterator<Item = u32> {
        [
            self.normal,
            self.base,
            self.metal,
            self.emission,
            self.transmission,
        ]
        .into_iter()
        .flatten()
    }
    pub fn primary(self) -> u32 {
        // In the absence of authored tangents, derivatives of this channel
        // determine the orientation of the tangent-space normal map.
        self.indices().next().unwrap_or(0)
    }
    pub fn mixed(self) -> bool {
        let primary = self.primary();
        self.indices().any(|i| i != primary)
    }
    fn bindings(self, maps: &mut TextureSet) -> impl Iterator<Item = (u32, &mut TextureMap, Kind)> {
        [
            (self.normal, &mut maps.normal, Kind::Normal),
            (self.base, &mut maps.base_color, Kind::Base),
            (self.metal, &mut maps.metallic_roughness, Kind::Data),
            (self.emission, &mut maps.emission, Kind::Color),
            (self.transmission, &mut maps.transmission, Kind::Data),
        ]
        .into_iter()
        .filter_map(|(set, map, kind)| Some((set?, map.as_mut()?, kind)))
    }
}

pub(super) struct Binding {
    pub mesh: Arc<Mesh>,
    pub maps: Option<Arc<TextureSet>>,
    pub factor: Vec4,
    pub layout: Option<Layout>,
}

type Coordinates<'a> = BTreeMap<u32, Cow<'a, [Vec2]>>;

pub(super) fn resolve(
    primitive: &Primitive<'_>,
    mesh: &Arc<Mesh>,
    source: &SourceMaps,
    buffers: &[Vec<u8>],
    images: &mut Maps<'_>,
    budget: &mut Budget,
) -> Result<Binding, ImportError> {
    let channels = source.channels;
    let count = mesh.positions().len();
    let (factor, colors) = match colors::read(primitive, count, buffers, budget)? {
        colors::Colors::Uniform(factor) if !channels.mixed() => {
            return Ok(Binding {
                mesh: mesh.clone(),
                maps: source.maps.clone(),
                factor,
                layout: None,
            });
        }
        colors::Colors::Uniform(factor) => (factor, None),
        colors::Colors::Varying(values) => (Vec4::ONE, Some(values)),
    };
    let primary = channels.primary();
    let mut coords = Coordinates::new();
    if let Some(base) = mesh.uvs() {
        coords.insert(primary, Cow::Borrowed(base));
    }
    let reader = primitive.reader(|buffer| Some(buffers[buffer.index()].as_slice()));
    for set in channels.indices() {
        if coords.contains_key(&set) {
            continue;
        }
        let accessor = primitive
            .get(&Semantic::TexCoords(set))
            .ok_or(ImportError::MissingUv(set))?;
        scene::stream(&accessor, Dimensions::Vec2)?;
        if accessor.count() != count {
            return Err(Invalid("glTF UV and vertex counts disagree"));
        }
        budget.bytes(count, size_of::<Vec2>())?;
        let uv: Vec<_> = reader
            .read_tex_coords(set)
            .ok_or(ImportError::MissingUv(set))?
            .into_f32()
            .map(Vec2::from_array)
            .collect();
        if uv.iter().any(|v| !v.is_finite()) {
            return Err(Invalid("non-finite glTF UV"));
        }
        coords.insert(set, Cow::Owned(uv));
    }

    let textures = source.maps.as_deref().cloned().unwrap_or_default();
    if let Some(colors) = colors {
        return atlas::bake(
            mesh,
            channels,
            textures,
            &coords,
            Some(&colors),
            images,
            budget,
        );
    }
    let base = mesh.uvs().ok_or(ImportError::MissingUv(primary))?;
    let mut maps = textures.clone();
    let exact = channels.bindings(&mut maps).all(|(set, map, _)| {
        if set == primary {
            return true;
        }
        let secondary = &coords[&set];
        let Some(matrix) = relation(base, secondary) else {
            return false;
        };
        let original = map.transform;
        map.transform *= matrix;
        // A sheared UV transform cannot be represented by KHR_texture_transform
        // on export. Prefer a portable atlas to an unexportable scene.
        let (x, y) = (map.transform.matrix2.x_axis, map.transform.matrix2.y_axis);
        let edge = map.texture.width().max(map.texture.height()) as f32;
        map.transform.is_finite()
            && x.dot(y).abs() <= 1e-6 * x.length() * y.length()
            // Test after applying the authored transform, since high UV
            // tiling can magnify tiny differences between vertex streams.
            && base.iter().zip(secondary.iter()).all(|(&p, &q)| {
                map.transform.transform_point2(p)
                    .abs_diff_eq(original.transform_point2(q), 0.01 / edge)
            })
    });
    if exact {
        return Ok(Binding {
            mesh: mesh.clone(),
            maps: Some(Arc::new(maps)),
            factor,
            layout: None,
        });
    }
    let mut binding = atlas::bake(mesh, channels, textures, &coords, None, images, budget)?;
    binding.factor = factor;
    Ok(binding)
}

// Construct a well-conditioned reference triangle spanning the UV stream,
// then verify every vertex, including disconnected and overlapping islands.
fn relation(source: &[Vec2], dest: &[Vec2]) -> Option<Affine2> {
    if source == dest {
        return Some(Affine2::IDENTITY);
    }
    if dest.iter().all(|&v| v == dest[0]) {
        return Some(Affine2::from_mat2_translation(Mat2::ZERO, dest[0]));
    }
    let edge = |v: &[Vec2], i: usize| v[i].as_dvec2() - v[0].as_dvec2();
    let coordinate = |i| edge(source, i);
    let i = (1..source.len()).max_by(|&i, &j| {
        coordinate(i)
            .length_squared()
            .total_cmp(&coordinate(j).length_squared())
    })?;
    let axis = coordinate(i);
    let area = |j| axis.perp_dot(coordinate(j)).abs();
    let j = (1..source.len()).max_by(|&i, &j| area(i).total_cmp(&area(j)))?;
    if area(j) == 0. {
        return None;
    }
    let frame = |v: &[Vec2]| DMat2::from_cols(edge(v, i), edge(v, j));
    let linear = frame(dest) * frame(source).inverse();
    let offset = dest[0].as_dvec2() - linear * source[0].as_dvec2();
    Some(Affine2::from_mat2_translation(
        linear.as_mat2(),
        offset.as_vec2(),
    ))
}

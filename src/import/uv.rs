//! Reduce per-map glTF UV selection to the renderer's single mesh channel.
//! Common affine relations preserve source images and sampler semantics.
//! Independent layouts need a new parameterization (see atlas).
mod atlas;
mod colors;

use super::{
    ImportError::{self, Invalid},
    Instance, Material, Mesh,
    budget::Budget,
    images::Maps,
    scene,
};
use crate::texture::{Optics, TextureMap, TextureSet};
use glam::{Affine2, DMat2, Mat2, Mat4, Vec2, Vec4};
use gltf::{Primitive, Semantic, accessor::Dimensions};
use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

pub(super) use atlas::Layout;

#[derive(Clone, Default)]
pub(super) struct SourceMaps {
    pub maps: Option<Arc<TextureSet>>,
    pub channels: Channels,
    pub animated_uv: bool,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Channels {
    pub normal: Option<u32>,
    pub base: Option<u32>,
    pub metal: Option<u32>,
    pub emission: Option<u32>,
    pub transmission: Option<u32>,
    pub thickness: Option<u32>,
    pub intensity: Option<u32>,
    pub film: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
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
            self.thickness,
            self.intensity,
            self.film,
        ]
        .into_iter()
        .flatten()
    }
    fn bindings(self, layers: &mut Layers) -> impl Iterator<Item = (u32, &mut TextureMap, Kind)> {
        let maps = &mut layers.maps;
        let (thickness, intensity, film) = if let Some(optics) = &mut layers.optics {
            (
                optics.thickness.as_mut().map(|t| &mut t.map),
                optics.intensity.as_mut(),
                optics.film.as_mut(),
            )
        } else {
            (None, None, None)
        };
        [
            (self.normal, maps.normal.as_mut(), Kind::Normal),
            (self.base, maps.base_color.as_mut(), Kind::Base),
            (self.metal, maps.metallic_roughness.as_mut(), Kind::Data),
            (self.emission, maps.emission.as_mut(), Kind::Color),
            (self.transmission, maps.transmission.as_mut(), Kind::Data),
            (self.thickness, thickness, Kind::Data),
            (self.intensity, intensity, Kind::Data),
            (self.film, film, Kind::Data),
        ]
        .into_iter()
        .filter_map(|(set, map, kind)| Some((set?, map?, kind)))
    }
}

// Resolve the four optical maps independently. Each may select a
// different UV stream, sampler, image or KHR_texture_transform.
struct Layers {
    maps: TextureSet,
    optics: Option<Optics>,
}

impl SourceMaps {
    fn layers(&self) -> Layers {
        let mut maps = self.maps.as_deref().cloned().unwrap_or_default();
        let optics = maps.take_optics();
        Layers { maps, optics }
    }
}

impl Layers {
    fn finish(mut self) -> Arc<TextureSet> {
        if let Some(optics) = self.optics {
            self.maps.attach_optics(optics);
        }
        Arc::new(self.maps)
    }
}

/// Texture inputs to one primitive. The map keys are glTF material indices,
/// so a finish shared between several named variants is processed once.
#[derive(Clone)]
pub(super) struct Sources {
    default: SourceMaps,
    pub variants: BTreeMap<usize, SourceMaps>,
}

impl Sources {
    pub fn new(default: SourceMaps) -> Self {
        Self {
            default,
            variants: BTreeMap::new(),
        }
    }

    fn iter(&self) -> impl Iterator<Item = &SourceMaps> {
        std::iter::once(&self.default).chain(self.variants.values())
    }

    fn iter_mut(&mut self) -> impl Iterator<Item = &mut SourceMaps> {
        std::iter::once(&mut self.default).chain(self.variants.values_mut())
    }

    fn channels(&self) -> impl Iterator<Item = u32> {
        self.iter()
            .flat_map(|s| s.channels.indices().chain(s.animated_uv.then_some(0)))
    }

    pub fn primary(&self) -> u32 {
        // A shader map can appear after frame zero. Keep its native
        // coordinates so subsequent poses can replace the whole map set.
        if self.iter().any(|s| s.animated_uv) {
            return 0;
        }
        // Without explicit tangents, derivatives of the normal map channel
        // determine its tangent space. Prefer the default finish's basis.
        self.iter()
            .find_map(|s| s.channels.normal)
            .or_else(|| self.channels().next())
            .unwrap_or(0)
    }
}

pub(super) struct Binding {
    pub original: Arc<Mesh>,
    pub layout: Option<Layout>,
    mesh: Arc<Mesh>,
    sources: Sources,
    pub factor: Vec4,
}

impl Binding {
    pub fn instance(
        &self,
        mut material: Material,
        alternate_material: Option<usize>,
        world: Mat4,
    ) -> Instance {
        material.albedo *= self.factor.truncate();
        material.opacity *= self.factor.w;
        let mut part = Instance::new(self.mesh.clone(), material).with_transform(world);
        let source =
            alternate_material.map_or(&self.sources.default, |i| &self.sources.variants[&i]);
        part.textures = source.maps.clone();
        part
    }
}

type Coordinates<'a> = BTreeMap<u32, Cow<'a, [Vec2]>>;

pub(super) fn resolve(
    primitive: &Primitive<'_>,
    mesh: Arc<Mesh>,
    mut sources: Sources,
    images: &mut Maps<'_>,
    budget: &mut Budget,
) -> Result<Binding, ImportError> {
    let buffers = images.buffers();
    let count = mesh.positions().len();
    let primary = sources.primary();
    if mesh.uvs().is_none() && sources.channels().next().is_some() {
        return Err(ImportError::MissingUv(primary));
    }
    let (factor, colors) = match colors::read(primitive, count, buffers, budget)? {
        colors::Colors::Uniform(factor) => (factor, None),
        colors::Colors::Varying(values) => (Vec4::ONE, Some(values)),
    };
    let mixed = sources.channels().any(|i| i != primary);
    if !mixed && colors.is_none() {
        return Ok(Binding {
            original: mesh.clone(),
            mesh,
            sources,
            factor,
            layout: None,
        });
    }
    let mut coords = Coordinates::new();
    if let Some(base) = mesh.uvs() {
        coords.insert(primary, Cow::Borrowed(base));
    }
    let reader = primitive.reader(|buffer| Some(buffers[buffer.index()].as_slice()));
    for set in sources.channels() {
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

    if colors.is_none()
        && let Some(exact) = remap(&mesh, &sources, &coords, primary)
    {
        return Ok(Binding {
            original: mesh.clone(),
            mesh,
            sources: exact,
            factor,
            layout: None,
        });
    }
    if sources.iter().any(|s| s.animated_uv) {
        return Err(Invalid(
            "animated glTF shader maps require UV0 without a face atlas; use uniform vertex colors and compatible variant UVs",
        ));
    }
    let layout = atlas::bake(
        &mesh,
        &mut sources,
        &coords,
        colors.as_deref(),
        images,
        budget,
    )?;
    Ok(Binding {
        mesh: Arc::new(layout.expand(&mesh)?),
        original: mesh,
        sources,
        factor,
        layout: Some(layout),
    })
}

// Fold aligned channels into KHR_texture_transform. Work on a separate
// copy so a single incompatible map can trigger a clean bake of all inputs.
fn remap(
    mesh: &Mesh,
    sources: &Sources,
    coords: &Coordinates<'_>,
    primary: u32,
) -> Option<Sources> {
    let base = mesh.uvs()?;
    let mut result = sources.clone();
    // A family of finishes can have dozens of maps on the same channel.
    // Solve the inter-channel transformation only once per UV stream.
    let mut relations = BTreeMap::new();
    for source in result.iter_mut() {
        if source.channels.indices().all(|set| set == primary) {
            continue;
        }
        let mut layers = source.layers();
        for (set, map, kind) in source.channels.bindings(&mut layers) {
            if set == primary {
                continue;
            }
            let secondary = &coords[&set];
            if kind == Kind::Normal && mesh.tangents().is_none() && base != secondary.as_ref() {
                // Even rotated UVs may require a different tangent frame.
                return None;
            }
            let original = map.transform;
            let matrix = relations
                .entry(set)
                .or_insert_with(|| relation(base, secondary));
            map.transform *= *matrix.as_ref()?;
            // A sheared UV transform cannot be represented on export.
            let (x, y) = (map.transform.matrix2.x_axis, map.transform.matrix2.y_axis);
            let edge = map.texture.width().max(map.texture.height()) as f32;
            if !map.transform.is_finite()
                || x.dot(y).abs() > 1e-6 * x.length() * y.length()
                // High tiling can amplify a tiny difference in the source UVs.
                || !base.iter().zip(secondary.iter()).all(|(&p, &q)| {
                    map.transform.transform_point2(p)
                        .abs_diff_eq(original.transform_point2(q), 0.01 / edge)
                })
            {
                return None;
            }
        }
        source.maps = Some(layers.finish());
    }
    Some(result)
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

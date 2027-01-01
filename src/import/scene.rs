use super::{
    GltfScene,
    ImportError::{self, Invalid},
    Instance, Mesh, Motion, Scene,
    budget::Budget,
    deform::Deformation,
    materials,
    rig::Rig,
    uv,
};
use crate::export::MaterialVariant;
use glam::{Mat4, Vec2, Vec3, Vec4};
use gltf::{
    Accessor, Primitive, Semantic,
    accessor::{DataType, Dimensions},
    mesh::Mode,
};
use std::{
    collections::{HashMap, VecDeque, hash_map::Entry},
    sync::Arc,
};

pub(super) struct Resources<'a> {
    pub surfaces: &'a [materials::Surface],
    pub buffers: &'a [Vec<u8>],
    pub root: Option<&'a std::path::Path>,
}

#[derive(Default)]
struct Bindings(HashMap<(usize, usize, Option<usize>), uv::Binding>);

impl Bindings {
    fn apply(
        &mut self,
        primitive: &Primitive<'_>,
        key: (usize, usize, Option<usize>),
        source: uv::SourceMaps,
        instance: &mut Instance,
        maps: &mut super::images::Maps<'_>,
        budget: &mut Budget,
    ) -> Result<Option<uv::Layout>, ImportError> {
        if source.maps.is_some() && instance.mesh.uvs().is_none() {
            return Err(ImportError::MissingUv(source.channels.primary()));
        }
        if !source.channels.mixed() && primitive.get(&Semantic::Colors(0)).is_none() {
            instance.textures = source.maps;
            return Ok(None);
        }
        // UV selections and vertex colors depend on both the primitive and
        // material. Repeated nodes share the same bake across all variants.
        let binding = match self.0.entry(key) {
            Entry::Occupied(slot) => slot.into_mut(),
            Entry::Vacant(slot) => {
                let buffers = maps.buffers();
                slot.insert(uv::resolve(
                    primitive,
                    &instance.mesh,
                    &source,
                    buffers,
                    maps,
                    budget,
                )?)
            }
        };
        instance.mesh = binding.mesh.clone();
        instance.textures = binding.maps.clone();
        instance.material.albedo *= binding.factor.truncate();
        instance.material.opacity *= binding.factor.w;
        Ok(binding.layout)
    }
}

/// Breadth-first order keeps IDs stable and avoids recursion on deep assemblies.
pub(super) fn assemble(
    document: &gltf::Document,
    scene: gltf::Scene<'_>,
    resources: Resources<'_>,
    mut alternatives: Option<&mut Vec<MaterialVariant>>,
    mut motion: Option<Motion>,
    budget: &mut Budget,
) -> Result<GltfScene, ImportError> {
    let Resources {
        surfaces,
        buffers,
        root,
    } = resources;
    let mut rig = Rig::default();
    let mut maps = super::images::Maps::new(buffers, root);
    if scene.nodes().len() > document.nodes().len() {
        return Err(Invalid("repeated glTF scene root"));
    }
    budget.bytes(document.nodes().len(), 256)?;
    budget.bytes(surfaces.len(), size_of::<materials::Surface>())?;
    let mut queue: VecDeque<_> = scene.nodes().map(|n| (n, Mat4::IDENTITY, None)).collect();
    let mut worlds = vec![Mat4::ZERO; document.nodes().len()];
    let mut deformers = Vec::new();
    let mut out = Scene::default();
    let mut meshes = HashMap::new();
    let mut bindings = Bindings::default();
    let mut variants = Vec::new();
    for variant in document.variants().into_iter().flatten() {
        budget.bytes(1, size_of::<String>() + variant.name().len())?;
        variants.push(variant.name().to_owned());
        if let Some(finishes) = alternatives.as_mut() {
            budget.bytes(1, size_of::<MaterialVariant>() + variant.name().len())?;
            finishes.push(MaterialVariant::new(variant.name()));
        }
    }
    while let Some((node, parent, parent_id)) = queue.pop_front() {
        if worlds[node.index()] != Mat4::ZERO {
            return Err(Invalid("repeated glTF node or cycle"));
        }
        if node.skin().is_some() && node.mesh().is_none() {
            return Err(Invalid("glTF skin requires a mesh"));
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
        if let Some(clip) = motion.as_mut() {
            clip.bind_node(node.index(), parent_id, node.transform());
        }
        rig.visit(&node, world, &mut out.lighting, budget)?;
        worlds[node.index()] = world;
        if queue.len() + node.children().len() > worlds.len() {
            return Err(Invalid("repeated glTF node or cycle"));
        }
        queue.extend(
            node.children()
                .map(|child| (child, world, Some(node.index()))),
        );
        let Some(mesh) = node.mesh() else { continue };
        let target_count = mesh
            .primitives()
            .next()
            .map_or(0, |p| p.morph_targets().len());
        let rest = node.weights().or_else(|| mesh.weights());
        if rest.is_some_and(|w| w.len() != target_count || w.iter().any(|x| !x.is_finite())) {
            return Err(Invalid("invalid default morph weights"));
        }
        for primitive in mesh.primitives() {
            if primitive.morph_targets().len() != target_count {
                return Err(Invalid(
                    "glTF mesh primitives disagree on morph target count",
                ));
            }
            if primitive.mode() != Mode::Triangles {
                return Err(Invalid("glTF requires triangle lists"));
            }
            let positions = primitive
                .get(&Semantic::Positions)
                .ok_or(Invalid("missing glTF positions"))?;
            let normals = primitive.get(&Semantic::Normals);
            let vertices = positions.count();
            let indices = primitive.indices().map_or(vertices, |a| a.count());
            budget.instance(vertices, indices)?;
            let mat = primitive.material();
            let surface = mat.index().map(|i| surfaces[i]).unwrap_or_default();
            let source = maps.get(&mat, surface.normal)?;
            let primary = source.channels.primary();
            // Blender can emit separate meshes that differ only by material.
            let key = (
                positions.index(),
                normals.as_ref().map(Accessor::index),
                primitive
                    .get(&Semantic::TexCoords(primary))
                    .map(|a| a.index()),
                primitive.get(&Semantic::Tangents).map(|a| a.index()),
                primitive.indices().map(|a| a.index()),
            );
            let key_uv = key.2;
            let geometry = match meshes.entry(key) {
                Entry::Occupied(slot) => Arc::clone(slot.get()),
                Entry::Vacant(slot) => {
                    budget.bytes(vertices, 48)?;
                    budget.bytes(indices, 4)?;
                    Arc::clone(slot.insert(Arc::new(decode(
                        &primitive, positions, normals, buffers, primary,
                    )?)))
                }
            };
            let mut instance =
                Instance::new(geometry.clone(), surface.material).with_transform(world);
            let key = |id| (mesh.index(), primitive.index(), id);
            let layout = bindings.apply(
                &primitive,
                key(mat.index()),
                source,
                &mut instance,
                &mut maps,
                budget,
            )?;
            if target_count > 0 || node.skin().is_some() {
                let deformation = Deformation::read(
                    &primitive,
                    node.skin(),
                    rest,
                    &geometry,
                    buffers,
                    budget,
                    layout,
                )?;
                deformers.push((out.instances.len(), deformation, surface.rotation));
            } else if let Some(rotation) = surface.rotation {
                materials::orient(&mut instance, rotation);
            }
            let id = out.push(instance);
            if let Some(finishes) = alternatives.as_mut() {
                for mapping in primitive.mappings() {
                    // A small source mapping can fan out to many scene nodes.
                    budget.bytes(
                        mapping.variants().len(),
                        2 * size_of::<MaterialVariant>() + 256,
                    )?;
                    let alt = mapping.material();
                    let index = alt
                        .index()
                        .ok_or(Invalid("missing glTF variant material"))?;
                    let finish = surfaces[index];
                    let source = maps.get(&alt, finish.normal)?;
                    let channel = source.channels.primary();
                    if source.maps.is_some()
                        && channel != primary
                        && primitive
                            .get(&Semantic::TexCoords(channel))
                            .map(|a| a.index())
                            != key_uv
                    {
                        return Err(Invalid(
                            "material variants use different UV channels, load one finish at a time",
                        ));
                    }
                    let mut part =
                        Instance::new(geometry.clone(), finish.material).with_transform(world);
                    part.id = id;
                    let alt_layout = bindings.apply(
                        &primitive,
                        key(Some(index)),
                        source,
                        &mut part,
                        &mut maps,
                        budget,
                    )?;
                    if part.textures.is_some() && alt_layout != layout {
                        return Err(Invalid(
                            "material variants need different UV atlases, load one finish at a time",
                        ));
                    }
                    if let Some(angle) = finish.rotation {
                        materials::orient(&mut part, angle);
                    }
                    for &variant in mapping.variants() {
                        finishes[variant as usize].capture(&part);
                    }
                }
            }
            if let Some(clip) = motion.as_mut() {
                clip.bind_instance(id, node.index(), surface.rotation);
            }
        }
    }
    if out.instances.is_empty() && rig.is_empty() {
        return Err(Invalid(
            "glTF scene contains no triangles, cameras or lights",
        ));
    }
    // Joint nodes can appear after the skinned mesh in traversal order.
    for (index, deformation, rotation) in deformers {
        let part = &mut out.instances[index];
        deformation.apply(part, &worlds, None)?;
        if let Some(angle) = rotation {
            materials::orient(part, angle);
        }
        if let Some(clip) = motion.as_mut() {
            clip.bind_deformation(part.id, deformation);
        }
    }
    let has_lighting = rig.restore_environment(scene.extras(), &mut out.lighting)?;
    Ok(GltfScene {
        index: scene.index(),
        name: scene.name().map(String::from),
        scene: out,
        cameras: rig.finish(motion.as_mut()),
        motion,
        has_lighting,
        variants,
    })
}

// gltf's typed readers rely on the caller to check component types, counts,
// strides and bounds before computing offsets.
pub(super) fn stream(a: &Accessor<'_>, dimensions: Dimensions) -> Result<(), ImportError> {
    let view = a.view().ok_or(Invalid("missing glTF buffer view"))?;
    let valid = match dimensions {
        Dimensions::Scalar => {
            matches!(a.data_type(), DataType::U8 | DataType::U16 | DataType::U32)
                && !a.normalized()
                && view.stride().is_none()
        }
        Dimensions::Vec2 if a.normalized() => matches!(a.data_type(), DataType::U8 | DataType::U16),
        _ => a.data_type() == DataType::F32 && !a.normalized(),
    };
    if !valid {
        return Err(Invalid("invalid glTF geometry component type"));
    }
    check_layout(a, dimensions)
}

pub(super) fn check_layout(a: &Accessor<'_>, dimensions: Dimensions) -> Result<(), ImportError> {
    if a.dimensions() != dimensions
        || a.sparse().is_some()
        || !(1..=16_777_216).contains(&a.count())
    {
        return Err(Invalid("invalid or sparse glTF accessor"));
    }
    check_extent(a)
}

pub(super) fn check_extent(a: &Accessor<'_>) -> Result<(), ImportError> {
    let view = a.view().ok_or(Invalid("missing glTF buffer view"))?;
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
    primary: u32,
) -> Result<Mesh, ImportError> {
    stream(&positions, Dimensions::Vec3)?;
    let uv = primitive.get(&Semantic::TexCoords(primary));
    let tangent = primitive.get(&Semantic::Tangents);
    for (attribute, dimensions) in [
        (&normals, Dimensions::Vec3),
        (&uv, Dimensions::Vec2),
        (&tangent, Dimensions::Vec4),
    ] {
        if let Some(a) = attribute {
            stream(a, dimensions)?;
            if a.count() != positions.count() {
                return Err(Invalid("glTF vertex attribute counts disagree"));
            }
        }
    }
    let reader = primitive.reader(|b| Some(buffers[b.index()].as_slice()));
    let points = reader
        .read_positions()
        .ok_or(Invalid("missing glTF positions"))?
        .map(Vec3::from_array)
        .collect();
    let faces = if let Some(indices) = primitive.indices() {
        stream(&indices, Dimensions::Scalar)?;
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
    if uv.is_some() {
        let coordinates = reader
            .read_tex_coords(primary)
            .ok_or(Invalid("missing glTF UVs"))?
            .into_f32()
            .map(Vec2::from_array)
            .collect();
        mesh = mesh.with_uvs(coordinates)?;
    }
    if tangent.is_some() {
        let directions = reader
            .read_tangents()
            .ok_or(Invalid("missing glTF tangents"))?
            .map(Vec4::from_array)
            .collect();
        mesh = mesh.with_tangents(directions)?;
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

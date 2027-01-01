//! Preview-specific records in the shared word-addressed texture atlas.
//! Keep UVs out of the resident vertex layout so plain CAD meshes pay no
//! extra vertex storage and mixed materials still share instanced draws.
use super::{GpuError, atlas::Atlas};
use crate::{Instance, Mesh, Scene, texture::TextureSet};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Weak},
};
use wgpu::{Device, util::DeviceExt};

// A weak reference keeps each address unique until this snapshot retires,
// without retaining the source mesh or its potentially large images.
type Offsets<T> = HashMap<usize, (Weak<T>, u32)>;

fn key<T>(asset: &Arc<T>) -> usize {
    Arc::as_ptr(asset).addr()
}

#[derive(Default)]
struct Assets {
    meshes: Offsets<Mesh>,
    sets: Offsets<TextureSet>,
}

pub(super) struct Textures {
    assets: Assets,
    pub buffer: wgpu::Buffer,
}

fn maps(instance: &Instance) -> Option<&Arc<TextureSet>> {
    instance
        .textures
        .as_ref()
        .filter(|s| instance.visible && !s.is_empty())
}

impl Assets {
    fn matches(&self, scene: &Scene) -> bool {
        let mut textured = false;
        for inst in &scene.instances {
            if let Some(set) = maps(inst) {
                textured = true;
                if !self.sets.contains_key(&key(set)) || !self.meshes.contains_key(&key(&inst.mesh))
                {
                    return false;
                }
            }
        }
        if !textured {
            return self.sets.is_empty();
        }
        // Visibility toggles can reuse still-live assets. Reclaim dead entries.
        self.sets.values().all(|(s, _)| s.strong_count() != 0)
            && self.meshes.values().all(|(m, _)| m.strong_count() != 0)
    }

    fn pack(scene: &Scene, limit: usize) -> Result<(Self, Vec<u32>), GpuError> {
        let mut assets = Self::default();
        let mut atlas = Atlas::new(limit);
        for inst in &scene.instances {
            let Some(set) = maps(inst) else { continue };
            if let Entry::Vacant(entry) = assets.sets.entry(key(set)) {
                let record = [
                    atlas.sampler(set.base_color.as_ref())?,
                    atlas.sampler(set.metallic_roughness.as_ref())?,
                    atlas.sampler(set.emission.as_ref())?,
                    atlas.sampler(set.transmission_texture())?,
                    atlas.sampler(set.normal.as_ref())?,
                    set.normal_scale.to_bits(),
                    atlas.sampler(set.iridescence_texture())?,
                    atlas.sampler(set.iridescence_thickness_texture())?,
                ];
                let offset = atlas.offset(record.len())?;
                atlas.data.extend(record);
                entry.insert((Arc::downgrade(set), offset));
            }
            let mesh = &inst.mesh;
            if let Entry::Vacant(entry) = assets.meshes.entry(key(mesh)) {
                let offset = attributes(&mut atlas, mesh)?;
                entry.insert((Arc::downgrade(mesh), offset));
            }
        }
        atlas.ggx_energy()?;
        Ok((assets, atlas.data))
    }
}

fn attributes(atlas: &mut Atlas, mesh: &Mesh) -> Result<u32, GpuError> {
    // Follow the expanded triangle order used by MeshCache. Store tangents
    // in model space so the same stream survives animation and reflections.
    let uvs = mesh
        .uvs()
        .ok_or_else(|| GpuError::Validation("textured mesh needs UVs".into()))?;
    let stride = if mesh.tangents().is_some() { 6 } else { 2 };
    let count = mesh
        .indices()
        .len()
        .saturating_mul(3 * stride)
        .saturating_add(1);
    let offset = atlas.offset(count)?;
    atlas.data.reserve(count);
    atlas.data.push(stride as u32);
    for &index in mesh.indices().iter().flatten() {
        atlas
            .data
            .extend(uvs[index as usize].to_array().map(f32::to_bits));
        if let Some(tangents) = mesh.tangents() {
            atlas
                .data
                .extend(tangents[index as usize].to_array().map(f32::to_bits));
        }
    }
    Ok(offset)
}

impl Textures {
    pub fn keys(&self, inst: &Instance) -> [u32; 4] {
        let mut keys = [inst.id, 0, 0, inst.material.transmission.to_bits()];
        if let Some(set) = maps(inst) {
            keys[1] = self.assets.sets[&key(set)].1;
            keys[2] = self.assets.meshes[&key(&inst.mesh)].1;
        }
        keys
    }
}

pub(super) fn prepare<'a>(
    cache: &'a mut Option<Textures>,
    device: &Device,
    scene: &Scene,
) -> Result<&'a Textures, GpuError> {
    if cache.as_ref().is_none_or(|t| !t.assets.matches(scene)) {
        let limits = device.limits();
        let limit = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size)
            .min(isize::MAX as u64);
        let (assets, data) = Assets::pack(scene, limit as usize)?;
        // Never overwrite a buffer held by a previously encoded pass.
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Ironshot preview textures"),
            usage: wgpu::BufferUsages::STORAGE,
            contents: bytemuck::cast_slice(&data),
        });
        *cache = Some(Textures { assets, buffer });
    }
    Ok(cache.as_ref().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    const ENERGY_BYTES: usize = crate::shading::energy::TABLE.len();
    use crate::{
        Material,
        shading::Iridescence,
        texture::{Texture, TextureMap},
    };
    use glam::{Mat4, Vec2, Vec3};

    #[test]
    fn film_samplers_share_texels_but_keep_per_instance_parameters() {
        let mesh = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]]).unwrap();
        let coating = Iridescence {
            factor: 0.75,
            ior: 1.45,
            minimum_nm: 375.,
            maximum_nm: 0.,
        };
        let map = TextureMap::new(Texture::from_rgba8(1, 1, vec![127, 64, 0, 255]).unwrap());
        let set = TextureSet::default().with_iridescence_textures(Some(map.clone()), Some(map));
        let mut inst = Instance::new(
            mesh.clone(),
            Material {
                iridescence: Some(coating),
                ..Default::default()
            },
        )
        .with_textures(set);

        // Without UVs the tracer falls back to uniform thickness, here zero.
        let mut atlas = Atlas::new(1024);
        assert_eq!(atlas.iridescence(&inst).unwrap(), 0);
        assert_eq!(atlas.data, [0]);

        inst.mesh = Arc::new(mesh.with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::Y]).unwrap());
        let offset = atlas.iridescence(&inst).unwrap() as usize;
        assert_ne!(offset, 0);
        assert_eq!(
            atlas.data[offset..offset + 4],
            [0.75_f32, 1.45, 375., 0.].map(f32::to_bits)
        );
        let samplers = &atlas.data[offset + 4..offset + 6];
        assert!(samplers.iter().all(|&s| atlas.data[s as usize] == 1));

        let mut scene = Scene::default();
        scene.push(inst.clone());
        let (assets, data) = Assets::pack(&scene, ENERGY_BYTES + 1024).unwrap();
        let record = assets.sets[&key(inst.textures.as_ref().unwrap())].1 as usize;
        assert_eq!(data[record + 3], 0); // no implicit transmission map
        assert_eq!(&data[record + 6..record + 8], samplers);
        inst.material.iridescence = Some(Iridescence {
            factor: 0.,
            ..coating
        });
        scene.push(inst.clone());
        assert!(assets.matches(&scene));
        assert_eq!(Assets::pack(&scene, ENERGY_BYTES + 1024).unwrap().1, data);
        assert_eq!(atlas.iridescence(&inst).unwrap(), 0);
    }

    #[test]
    fn atlas_cost_depends_on_assets_not_instance_count() {
        let mesh = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]])
            .unwrap()
            .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::Y])
            .unwrap();
        let mut scene = Scene::default();
        let mut instance = Instance::new(mesh, Material::default());
        scene.push(instance.clone());
        let data = Assets::pack(&scene, ENERGY_BYTES + 4).unwrap().1;
        assert_eq!(data[0], 1);
        assert_eq!(data.len(), 1 + ENERGY_BYTES / 4);

        let map = TextureMap::new(Texture::from_rgba8(1, 1, vec![1, 2, 3, 4]).unwrap());
        instance = instance.with_textures(TextureSet {
            base_color: Some(map.clone()),
            emission: Some(map),
            ..Default::default()
        });
        for _ in 0..1024 {
            scene.push(instance.clone());
        }
        // The lighting table and its offset, one shared texel, two sampler
        // descriptors, one set, and the stride plus three UV pairs.
        let words = ENERGY_BYTES / 4 + 1 + 1 + 20 + 8 + 7;
        let (assets, data) = Assets::pack(&scene, words * 4).unwrap();
        assert_eq!(data.len(), words);
        assert_eq!(data[1], 0x04030201);
        assert!(matches!(
            Assets::pack(&scene, words * 4 - 1),
            Err(GpuError::Limit(_))
        ));
        scene.instances.reverse();
        scene.instances[0].transform = Mat4::from_rotation_y(0.8);
        scene.instances[1].visible = false;
        assert!(assets.matches(&scene));
        Arc::make_mut(scene.instances[0].textures.as_mut().unwrap()).emission = None;
        assert!(!assets.matches(&scene));
    }
}

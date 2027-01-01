//! Stable, shot-local material identities for Cryptomatte.
use super::Error;
use crate::{AlphaMode, Instance, Material, Scene, texture::TextureMap};
use std::collections::HashMap;

/// A material belongs to a set of parts, independent of their visible
/// surfaces or current animation pose. The zero ID denotes background.
#[derive(Clone, Debug, Default)]
pub struct MaterialIds(HashMap<u32, u32>);

impl MaterialIds {
    /// Group equal scalar parameters and matching samplers of shared
    /// texture images. The smallest part ID in each group names the finish.
    /// Build once before animation to keep IDs stable when materials change.
    pub fn from_scene(scene: &Scene) -> Self {
        let mut parts: Vec<_> = scene.instances.iter().collect();
        parts.sort_unstable_by_key(|p| p.id);
        let mut groups = HashMap::new();
        let mut ids = Self::default();
        for part in parts {
            let id = *groups.entry(material_key(part)).or_insert(part.id);
            ids.0.insert(part.id, id);
        }
        ids
    }

    /// Assign an explicit nonzero ID, e.g. from an application's material library.
    pub fn assign(&mut self, part: u32, material: u32) -> Result<(), Error> {
        if part == 0 || material == 0 {
            return Err(Error::MaterialId);
        }
        self.0.insert(part, material);
        Ok(())
    }

    /// Zero denotes a miss or an unassigned part.
    pub fn get(&self, part: u32) -> u32 {
        self.0.get(&part).copied().unwrap_or(0)
    }

    pub(super) fn finishes(&self) -> std::collections::HashSet<u32> {
        self.0.values().copied().collect()
    }

    #[cfg(feature = "cycles")]
    pub(super) fn assignments(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.0.iter().map(|(&part, &material)| (part, material))
    }

    pub(super) fn validate(&self, scene: &Scene) -> Result<(), Error> {
        if scene
            .instances
            .iter()
            .any(|p| p.visible && self.get(p.id) == 0)
        {
            return Err(Error::MaterialId);
        }
        Ok(())
    }
}

fn bits(x: f32) -> u32 {
    if x == 0. { 0 } else { x.to_bits() }
}

fn sampler(map: &TextureMap) -> impl Eq + std::hash::Hash + use<> {
    (
        map.texture.rgba().as_ptr(),
        map.wrap_u as u8,
        map.wrap_v as u8,
        map.filter as u8,
        map.transform.to_cols_array().map(bits),
    )
}

// The image pointers only participate in equality during this call's
// parent iteration. They never influence the assigned numeric IDs.
fn material_key(part: &Instance) -> impl Eq + std::hash::Hash + use<> {
    let Material {
        albedo,
        opacity,
        alpha_mode,
        roughness,
        metallic,
        emission,
        base_ior,
        abbe,
        iridescence,
        clearcoat,
        coat_roughness,
        coat_ior,
        transmission,
        absorption,
        scattering,
        phase_g,
        anisotropy,
        tangent,
        subsurface,
    } = part.material;
    let alpha = match alpha_mode {
        AlphaMode::Opaque => (0, 0),
        AlphaMode::Blend => (1, 0),
        AlphaMode::Mask { cutoff } => (2, bits(cutoff)),
    };
    let maps = part.textures.as_deref().map(|m| {
        let bindings = [
            m.base_color.as_ref(),
            m.metallic_roughness.as_ref(),
            m.normal.as_ref(),
            m.emission.as_ref(),
            m.transmission_texture(),
            m.thickness_texture(),
            m.iridescence_texture(),
            m.iridescence_thickness_texture(),
        ];
        (
            bits(m.normal_scale),
            m.thickness_factor().map(bits),
            bindings.map(|m| m.map(sampler)),
        )
    });
    (
        alpha,
        iridescence.map(|film| [film.factor, film.ior, film.minimum_nm, film.maximum_nm].map(bits)),
        [albedo, emission, absorption, tangent].map(|v| v.to_array().map(bits)),
        [
            opacity,
            roughness,
            metallic,
            base_ior,
            abbe,
            clearcoat,
            coat_roughness,
            coat_ior,
            transmission,
            scattering,
            phase_g,
            anisotropy,
            subsurface,
        ]
        .map(bits),
        maps,
    )
}

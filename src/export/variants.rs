use super::{Buffers, ExportError, Materials, Scene, Value, json};
use crate::{Instance, Material, SceneError, texture::TextureSet};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

#[derive(Clone, Debug)]
struct Finish {
    material: Material,
    textures: Option<Arc<TextureSet>>,
}

/// One named KHR_materials_variants finish, keyed by the host's part IDs.
/// Unmapped parts keep their default surfaces, including any textures.
#[derive(Clone, Debug)]
pub struct MaterialVariant {
    pub name: String,
    parts: BTreeMap<u32, Finish>,
}

impl MaterialVariant {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            parts: BTreeMap::new(),
        }
    }

    /// Replace the complete surface for one ID. Pass None to remove maps.
    pub fn insert(&mut self, id: u32, material: Material, textures: Option<Arc<TextureSet>>) {
        self.parts.insert(id, Finish { material, textures });
    }

    /// Copy the finish from an instance, sharing any texture storage.
    pub fn capture(&mut self, part: &Instance) {
        self.insert(part.id, part.material, part.textures.clone());
    }

    /// Apply overrides to a fresh copy of the default scene. All bindings
    /// are checked before modifying any part.
    pub fn apply(&self, scene: &mut Scene) -> Result<(), ExportError> {
        scene.validate()?;
        bindings(scene, std::slice::from_ref(self))?;
        for part in &mut scene.instances {
            if let Some(finish) = self.parts.get(&part.id) {
                part.material = finish.material;
                part.textures = finish.textures.clone();
            }
        }
        Ok(())
    }
}

// Index sparse overrides by part once. Allocating a rectangular parts ×
// variants table would be particularly expensive for large assemblies.
pub(super) struct Bindings<'a>(HashMap<u32, Vec<(usize, &'a Finish)>>);

pub(super) fn bindings<'a>(
    scene: &Scene,
    variants: &'a [MaterialVariant],
) -> Result<Bindings<'a>, ExportError> {
    let mut by_part = Bindings(HashMap::new());
    if variants.is_empty() {
        return Ok(by_part);
    }
    let parts: HashMap<_, _> = scene.instances.iter().map(|p| (p.id, p)).collect();
    for (index, variant) in variants.iter().enumerate() {
        for (&id, finish) in &variant.parts {
            let part = parts.get(&id).ok_or(ExportError::VariantPart(id))?;
            if !finish.material.is_valid() {
                return Err(SceneError::Material(id).into());
            }
            if let Some(maps) = &finish.textures
                && (!maps.is_valid() || (!maps.is_empty() && part.mesh.uvs().is_none()))
            {
                return Err(SceneError::Textures(id).into());
            }
            by_part.0.entry(id).or_default().push((index, finish));
        }
    }
    Ok(by_part)
}

// Order both material groups and their variant indices deterministically.
// This is also part of the glTF mesh key, alongside geometry and default finish.
pub(super) type Groups = BTreeMap<usize, Vec<usize>>;

impl Bindings<'_> {
    pub fn groups(
        &self,
        id: u32,
        materials: &mut Materials,
        data: &mut Buffers,
    ) -> Result<Groups, ExportError> {
        let mut groups = Groups::new();
        if let Some(list) = self.0.get(&id) {
            for &(index, finish) in list {
                let material =
                    materials.insert(&finish.material, finish.textures.as_deref(), data)?;
                groups.entry(material).or_default().push(index);
            }
        }
        Ok(groups)
    }
}

const EXTENSION: &str = "KHR_materials_variants";

pub(super) fn primitive(target: &mut Value, groups: &Groups) {
    if !groups.is_empty() {
        target["extensions"][EXTENSION]["mappings"] = Value::Array(
            groups
                .iter()
                .map(|(material, variants)| json!({"material":material,"variants":variants}))
                .collect(),
        );
    }
}

pub(super) fn write(doc: &mut Value, variants: &[MaterialVariant]) {
    if variants.is_empty() {
        return;
    }
    doc["extensions"][EXTENSION]["variants"] = Value::Array(
        variants
            .iter()
            .map(|variant| json!({"name":variant.name}))
            .collect(),
    );
    if doc["extensionsUsed"].is_null() {
        doc["extensionsUsed"] = json!([]);
    }
    doc["extensionsUsed"]
        .as_array_mut()
        .unwrap()
        .push(json!(EXTENSION));
}

//! Source assignments are independent of the first camera interaction.
//! Keep the sensor-band scratch space on the stack, not in each film pixel.
use super::Error;
use crate::Scene;
use glam::Vec3;
use std::collections::BTreeMap;

const LIMIT: usize = 32;
const OTHER: &str = "Other";

/// An origin of light. Analytic light indices are zero-based in their
/// respective [Lighting](crate::Lighting) lists. Meshes use stable part IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LightSource {
    Directional(usize),
    Punctual(usize),
    Area(usize),
    Mesh(u32),
    /// HDRI, ambient and studio illumination, including reflected sky.
    Environment,
    /// Direct camera backdrop only.
    Background,
}

/// Named partitions of scene illumination. Unassigned sources always
/// contribute to the first group, named `Other`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightGroups {
    names: Vec<String>,
    assignments: BTreeMap<LightSource, usize>,
}

impl Default for LightGroups {
    fn default() -> Self {
        Self {
            names: vec![OTHER.into()],
            assignments: BTreeMap::new(),
        }
    }
}

impl LightGroups {
    /// Assign a source once. Reuse a name to group multiple sources.
    /// Up to 31 names may be added, each using 1–64 ASCII letters,
    /// digits, hyphens or underscores.
    pub fn assign(&mut self, name: &str, source: LightSource) -> Result<(), Error> {
        if name == OTHER
            || !(1..=64).contains(&name.len())
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(Error::GroupName);
        }
        if self.assignments.contains_key(&source) {
            return Err(Error::DuplicateSource(source));
        }
        let slot = match self.names.iter().position(|n| n == name) {
            Some(index) => index,
            None if self.names.len() == LIMIT => return Err(Error::GroupLimit),
            None => {
                self.names.push(name.into());
                self.names.len() - 1
            }
        };
        self.assignments.insert(source, slot);
        Ok(())
    }

    /// Check every source index and part ID. A hidden or temporarily dark
    /// animated light retains its assignment and contributes zero.
    pub fn validate(&self, scene: &Scene) -> Result<(), Error> {
        let lights = &scene.lighting;
        for &source in self.assignments.keys() {
            let valid = match source {
                LightSource::Directional(i) => i < lights.lights.len(),
                LightSource::Punctual(i) => i < lights.punctual.len(),
                LightSource::Area(i) => i < lights.areas.len(),
                LightSource::Mesh(id) => id != 0 && scene.instances.iter().any(|p| p.id == id),
                LightSource::Environment | LightSource::Background => true,
            };
            if !valid {
                return Err(Error::MissingSource(source));
            }
        }
        Ok(())
    }

    /// In assignment order, starting with the catch-all group.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub(crate) fn slot(&self, source: LightSource) -> usize {
        self.assignments.get(&source).copied().unwrap_or(0)
    }
}

pub(super) struct GroupRecord<'a> {
    config: &'a LightGroups,
    values: [Vec3; LIMIT],
}

impl<'a> GroupRecord<'a> {
    pub(super) fn new(config: &'a LightGroups) -> Self {
        Self {
            config,
            values: [Vec3::ZERO; LIMIT],
        }
    }

    pub(super) fn record(&mut self, source: LightSource, value: Vec3) {
        let slot = self.config.slot(source);
        self.values[slot] += value;
    }

    pub(super) fn values(&self) -> &[Vec3] {
        &self.values[..self.config.names.len()]
    }

    pub(super) fn values_mut(&mut self) -> &mut [Vec3] {
        &mut self.values[..self.config.names.len()]
    }
}

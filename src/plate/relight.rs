//! Change the contribution of selected light groups, preserving the rest of
//! the image (including unassigned light) and the original beauty alpha.
use super::Pixels;
use anyhow::{Context, Result, ensure};
use ironshot::glam::Vec3;
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Gain {
    Uniform(f32),
    Tint([f32; 3]),
    Keys(Vec<(u32, [f32; 3])>),
}

impl Gain {
    fn valid(&self, frames: u32) -> bool {
        let ok = |v: &[f32; 3]| v.iter().all(|g| (0.0..=1024.0).contains(g));
        match self {
            Self::Uniform(g) => ok(&[*g; 3]),
            Self::Tint(rgb) => ok(rgb),
            Self::Keys(keys) => {
                !keys.is_empty()
                    && keys.windows(2).all(|p| p[0].0 < p[1].0)
                    && keys.iter().all(|(i, rgb)| *i <= frames && ok(rgb))
            }
        }
    }

    fn value(&self, frame: f64) -> Vec3 {
        match self {
            Self::Uniform(v) => Vec3::splat(*v),
            Self::Tint(rgb) => Vec3::from_array(*rgb),
            Self::Keys(keys) => {
                let i = keys.partition_point(|k| f64::from(k.0) <= frame);
                let (a, rgb) = keys[i.saturating_sub(1)];
                let left = Vec3::from_array(rgb);
                let Some(&(b, right)) = keys.get(i) else {
                    return left;
                };
                if i == 0 {
                    return left;
                }
                let t = (frame - f64::from(a)) / f64::from(b - a);
                left.lerp(Vec3::from_array(right), t as f32)
            }
        }
    }
}

pub(crate) type Adjustments = BTreeMap<String, Gain>;

#[derive(Default)]
pub(super) struct Relight {
    start: u32,
    changes: Adjustments,
    layers: Vec<Pixels>,
    matte: Option<super::Selection>,
}

impl Relight {
    pub fn new(
        start: u32,
        end: u32,
        changes: Adjustments,
        matte: Option<super::Selection>,
    ) -> Result<Self> {
        ensure!(changes.len() <= 32, "relighting accepts up to 32 groups");
        for (name, gain) in &changes {
            ensure!(
                (1..=64).contains(&name.len())
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
                "invalid light group name {name:?}"
            );
            ensure!(
                gain.valid(end - start),
                "invalid gain or key order for light group {name}"
            );
        }
        Ok(Self {
            start,
            changes,
            layers: Vec::new(),
            matte,
        })
    }

    pub fn clear(&mut self) {
        self.layers.clear();
    }

    pub fn read(&mut self, path: &Path, pass: Option<&str>) -> Result<Pixels> {
        self.clear();
        if self.changes.is_empty() && self.matte.is_none() {
            return Pixels::read(path, pass);
        }
        let mut base = Pixels::read(path, Some("ViewLayer.Combined"))?;
        ensure!(
            base.data.len() * (self.changes.len() + 1) <= 67_108_864,
            "light groups and beauty exceed the 1 GiB plate cache limit"
        );
        for name in self.changes.keys() {
            let plane = Pixels::read(path, Some(&format!("ViewLayer.Combined_{name}")))
                .with_context(|| format!("reading EXR light group {name}"))?;
            ensure!(
                (plane.width, plane.height) == (base.width, base.height),
                "light group {name} dimensions differ from beauty"
            );
            self.layers.push(plane);
        }
        if let Some(selection) = &self.matte {
            selection.isolate(path, &mut base, &mut self.layers)?;
        }
        Ok(base)
    }

    pub fn deltas(&self, output_frame: f64) -> Vec<(&Pixels, Vec3)> {
        let f = output_frame - f64::from(self.start);
        let f = if (f - f.round()).abs() < 1e-6 {
            f.round()
        } else {
            f
        };
        self.layers
            .iter()
            .zip(self.changes.values())
            .map(|(p, gain)| (p, gain.value(f) - Vec3::ONE))
            .filter(|(_, delta)| *delta != Vec3::ZERO)
            .collect()
    }
}

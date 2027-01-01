//! Single-level alpha and Rec.709 luminance mattes.
use super::{Clip, Frame, Track};
use anyhow::{Context, Result, ensure};
use ironshot::glam::Vec3;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};
#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Alpha,
    Luma,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Mask {
    pub clip: String,
    #[serde(default)]
    mode: Mode,
    #[serde(default)]
    invert: bool,
}
#[derive(Default)]
pub(super) struct Masks {
    producers: BTreeMap<String, (Track, Option<usize>)>,
    targets: BTreeMap<usize, (Mask, Option<usize>)>,
}
impl Masks {
    pub fn bind(
        &mut self,
        clip: &mut Clip,
        name: Option<String>,
        visible: bool,
        mask: Option<Mask>,
        scope: Option<usize>,
    ) -> Result<bool> {
        if let Some(mask) = mask {
            ensure!(
                name.is_none(),
                "matte producers cannot themselves be masked"
            );
            self.targets.insert(clip.source, (mask, scope));
        }
        if let Some(name) = name {
            let mut producer = Track::default();
            producer.push(clip.clone())?;
            ensure!(
                self.producers.insert(name, (producer, scope)).is_none(),
                "duplicate matte source"
            );
            if !visible {
                clip.opacity = 0.;
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub fn check(&self) -> Result<()> {
        for (mask, scope) in self.targets.values() {
            let (_, owner) = self
                .producers
                .get(&mask.clip)
                .with_context(|| format!("unknown matte source {}", mask.clip))?;
            ensure!(scope == owner, "matte crosses an isolation boundary");
        }
        Ok(())
    }
    pub fn apply(
        &self,
        target: usize,
        mut image: Frame,
        now: Duration,
        cache: &mut BTreeMap<usize, Vec<[f32; 2]>>,
        mut render: impl FnMut(usize, Duration) -> Result<Frame>,
    ) -> Result<Frame> {
        let Some((mask, _)) = self.targets.get(&target) else {
            return Ok(image);
        };
        let (producer, _) = &self.producers[&mask.clip];
        let Some(sample) = producer.samples(now).next() else {
            if !mask.invert {
                image.planes_mut().rgba.fill(0);
            }
            return Ok(image);
        };
        let bytes = (cache.len() + 1) * image.width() as usize * image.height() as usize * 8;
        let values = match cache.entry(sample.source) {
            std::collections::btree_map::Entry::Occupied(v) => v.into_mut(),
            std::collections::btree_map::Entry::Vacant(v) => {
                ensure!(bytes <= 256 * 1024 * 1024, "matte coverage exceeds 256 MiB");
                let source = render(sample.source, sample.time)?;
                let rgb = source.linear().context("missing linear matte")?;
                let coverage = source
                    .rgba()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(rgb)
                    .map(|(p, c)| {
                        let a = f32::from(p[3]) / 255. * sample.opacity;
                        [
                            a,
                            (a * c.dot(Vec3::new(0.2126, 0.7152, 0.0722))).clamp(0., 1.),
                        ]
                    })
                    .collect();
                v.insert(coverage)
            }
        };
        let mode = match mask.mode {
            Mode::Alpha => 0,
            Mode::Luma => 1,
        };
        for (p, values) in image
            .planes_mut()
            .rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(values)
        {
            let a = if mask.invert {
                1. - values[mode]
            } else {
                values[mode]
            };
            p[3] = (a * f32::from(p[3])).round() as u8;
        }
        Ok(image)
    }
}

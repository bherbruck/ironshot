//! Stream browser plates through the native linear-light blend operators.
//! Only the current isolation, a transition pair and matte coverage survive
//! between draws. The host schedules hidden matte producers first.

use super::super::groups::Groups;
use crate::{
    Frame,
    edit::{BlendMode, Sample, Transition, blend::composite},
};
use anyhow::{Context, Result, bail, ensure};
use glam::{Affine2, Vec3};
use serde::Deserialize;
use std::{collections::BTreeMap, time::Duration};

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Alpha,
    Luma,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mask {
    clip: String,
    #[serde(default)]
    mode: Mode,
    #[serde(default)]
    invert: bool,
}

#[derive(Deserialize)]
#[serde(default)]
pub(super) struct Info {
    parent: Option<String>,
    matte_source: Option<String>,
    matte_visible: bool,
    track_matte: Option<Mask>,
    blend: String,
    opacity: f32,
    operation: String,
    amount: f32,
}

impl Default for Info {
    fn default() -> Self {
        Self {
            parent: None,
            matte_source: None,
            matte_visible: false,
            track_matte: None,
            blend: "normal".into(),
            opacity: 1.,
            operation: "over".into(),
            amount: 0.,
        }
    }
}

struct Coverage {
    owner: Option<usize>,
    pixels: Vec<[f32; 2]>,
}

impl Mask {
    fn apply(
        &self,
        image: &mut Frame,
        owner: Option<usize>,
        sources: &BTreeMap<String, Coverage>,
    ) -> Result<()> {
        let Some(source) = sources.get(&self.clip) else {
            // An inactive producer has zero coverage before inversion.
            if !self.invert {
                image.rgba.fill(0);
            }
            return Ok(());
        };
        ensure!(owner == source.owner, "matte crosses an isolation boundary");
        let channel = match self.mode {
            Mode::Alpha => 0,
            Mode::Luma => 1,
        };
        for (rgba, pair) in image
            .rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&source.pixels)
        {
            let a = pair[channel];
            let factor = if self.invert { 1. - a } else { a };
            rgba[3] = (factor * f32::from(rgba[3])).round() as u8;
        }
        Ok(())
    }
}

fn blank(width: u32, height: u32) -> Result<Frame> {
    let mut image = Frame::new(width, height)?;
    image.enable_linear();
    Ok(image)
}

// Source selection, retiming and fades have already happened in the host.
fn sample(blend: BlendMode, opacity: f32) -> Sample {
    Sample {
        source: 0,
        time: Duration::ZERO,
        opacity,
        blend,
        gain: 1.,
        sub_ns: 0.,
    }
}

pub(super) struct Composite {
    frame: f64,
    groups: Groups,
    output: Frame,
    isolated: Option<(usize, Frame)>,
    held: Option<(Frame, Sample)>,
    sources: BTreeMap<String, Coverage>,
}

impl Composite {
    pub(super) fn new(
        width: u32,
        height: u32,
        frame: f64,
        groups: Groups,
        recycled: Option<Frame>,
    ) -> Result<Self> {
        ensure!(frame.is_finite(), "invalid project time");
        ensure!(
            width.saturating_mul(height) <= 8_388_608,
            "canvas exceeds eight megapixels"
        );
        let output = if let Some(mut canvas) =
            recycled.filter(|f| f.width() == width && f.height() == height)
        {
            canvas.linear.fill(Vec3::ZERO);
            canvas.rgba.fill(0);
            canvas.depth.fill(f32::INFINITY);
            canvas.ids.fill(0);
            canvas.faces.fill(0);
            canvas
        } else {
            blank(width, height)?
        };
        Ok(Self {
            frame,
            groups,
            output,
            isolated: None,
            held: None,
            sources: BTreeMap::new(),
        })
    }

    fn close(&mut self) -> Result<()> {
        if let Some((id, layer)) = self.isolated.take() {
            let (image, blend, opacity) = self
                .groups
                .finish(id, self.frame, layer)
                .context("could not resolve isolated group")?;
            composite(
                &mut self.output,
                (image, sample(blend, opacity)),
                None,
                None,
            );
        }
        Ok(())
    }

    fn remember(
        &mut self,
        name: &str,
        owner: Option<usize>,
        image: &Frame,
        opacity: f32,
    ) -> Result<()> {
        ensure!(!self.sources.contains_key(name), "duplicate matte source");
        // Match the native producer cache budget without a wasm32 overflow.
        let bytes = image.linear.len() * size_of::<[f32; 2]>();
        ensure!(
            self.sources.len() < (256 * 1024 * 1024) / bytes,
            "matte coverage exceeds 256 MiB"
        );
        let pixels = image
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(&image.linear)
            .map(|(p, rgb)| {
                let alpha = f32::from(p[3]) / 255. * opacity;
                let luma = rgb.dot(Vec3::new(0.2126, 0.7152, 0.0722));
                [alpha, (alpha * luma).clamp(0., 1.)]
            })
            .collect();
        self.sources
            .insert(name.to_owned(), Coverage { owner, pixels });
        Ok(())
    }

    fn activate(&mut self, owner: Option<usize>, size: [u32; 2]) -> Result<()> {
        // Hidden producers do not enter or close a run of visible layers.
        if self.isolated.as_ref().map(|(id, _)| *id) != owner {
            ensure!(
                self.held.is_none(),
                "transition crosses an isolation boundary"
            );
            self.close()?;
            if let Some(id) = owner {
                self.isolated = Some((id, blank(size[0], size[1])?));
            }
        }
        Ok(())
    }

    /// Ordinary source-over layers can write straight to the current group.
    /// Matte producers, transitions and effect stacks need an isolated frame.
    pub(super) fn direct(&mut self, info: &Info) -> Result<Option<(&mut Frame, Affine2, f32)>> {
        if self.held.is_some()
            || info.operation != "over"
            || info.blend != "normal"
            || info.track_matte.is_some()
            || info.matte_source.is_some()
        {
            return Ok(None);
        }
        ensure!((0.0..=1.).contains(&info.opacity), "invalid opacity");
        let id = self.groups.id(info.parent.as_deref())?;
        let size = [self.output.width(), self.output.height()];
        self.activate(self.groups.owner(id), size)?;
        let parent = self.groups.inner(id, self.frame, size);
        let dest = self
            .isolated
            .as_mut()
            .map_or(&mut self.output, |(_, layer)| layer);
        Ok(Some((dest, parent, info.opacity)))
    }

    pub(super) fn push(
        &mut self,
        info: &Info,
        draw: impl FnOnce(&Frame, Affine2) -> Result<Frame>,
    ) -> Result<()> {
        ensure!(
            (0.0..=1.).contains(&info.opacity) && (0.0..=1.).contains(&info.amount),
            "invalid layer opacity or transition amount"
        );
        ensure!(
            info.matte_source.is_none() || info.track_matte.is_none(),
            "matte producers cannot themselves be masked"
        );
        let transition = match (info.operation.as_str(), self.held.is_some()) {
            ("over" | "hold", false) => None,
            ("dissolve", true) => Some(Transition::Dissolve),
            ("wipe", true) => Some(Transition::Wipe),
            ("black", true) => Some(Transition::Black),
            _ => bail!("missing layer or unexpected transition"),
        };
        let blend = info.blend.parse()?;
        let id = self.groups.id(info.parent.as_deref())?;
        let owner = self.groups.owner(id);
        let hidden = info.matte_source.is_some() && !info.matte_visible;
        if info.opacity == 0. && info.operation == "over" && info.matte_source.is_none() {
            return Ok(());
        }
        let size = [self.output.width(), self.output.height()];
        let transform = self.groups.inner(id, self.frame, size);
        if !hidden {
            self.activate(owner, size)?;
        }
        let backdrop = self
            .isolated
            .as_ref()
            .map_or(&self.output, |(_, layer)| layer);
        let mut image = draw(backdrop, transform)?;
        ensure!(
            [image.width(), image.height()] == size && !image.linear.is_empty(),
            "expected a linear layer matching the canvas"
        );
        if let Some(name) = &info.matte_source {
            self.remember(name, owner, &image, info.opacity)?;
            if hidden {
                return Ok(());
            }
        }
        if let Some(mask) = &info.track_matte {
            mask.apply(&mut image, owner, &self.sources)?;
        }
        let layer = (image, sample(blend, info.opacity));
        // Both sides see the same backdrop until the pair is complete.
        let out = self
            .isolated
            .as_mut()
            .map_or(&mut self.output, |(_, layer)| layer);
        if let Some(mode) = transition {
            let first = self.held.take().context("missing outgoing layer")?;
            composite(out, first, Some(layer), Some((mode, info.amount)));
        } else if info.operation == "hold" {
            self.held = Some(layer);
        } else {
            composite(out, layer, None, None);
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<Frame> {
        ensure!(self.held.is_none(), "unfinished transition");
        self.close()?;
        Ok(self.output)
    }
}

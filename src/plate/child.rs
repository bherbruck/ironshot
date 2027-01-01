//! A completed child picture is a scene-linear premultiplied plate. Its
//! shutter belongs to its own clock, independently of the parent's taps.
use super::*;
use crate::{Args, Backend, project::Edit};
use anyhow::{Context, bail};
use ironshot::animation::FrameRate;
use ironshot::{
    Exposure,
    animation::{Shutter, ShutterKernel},
};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
use std::{path::Path, time::Duration};

pub(crate) type Children = BTreeMap<String, Rc<RefCell<Child>>>;

pub(crate) struct Child {
    edit: Edit,
    size: [u32; 2],
    shutter: Shutter,
    blurred: bool,
}
impl Child {
    pub(crate) fn load_all(
        path: &Path,
        args: &Args,
        docs: BTreeMap<String, serde_json::Value>,
    ) -> Result<Children> {
        let mut children = Children::new();
        let mut pixels = 0u64;
        for (id, mut doc) in docs {
            let obj = doc.as_object_mut().context("expected child film")?;
            ensure!(
                !obj.contains_key("compositions"),
                "only one level of compositions is supported"
            );
            let size: [u32; 2] =
                serde_json::from_value(obj.remove("size").context("composition needs a size")?)?;
            let [width, height] = size;
            ensure!(
                width > 0 && height > 0 && width <= 8192 && height <= 8192,
                "invalid child size"
            );
            pixels += u64::from(width) * u64::from(height);
            ensure!(
                pixels <= 3840 * 2160 && children.len() < 4,
                "composition canvas budget exceeded"
            );
            obj.remove("markers");
            let samples = obj.remove("shutter_samples");
            let degrees = obj.remove("shutter_deg");
            let (count, angle) = match (samples, degrees) {
                (Some(s), Some(d)) => (serde_json::from_value(s)?, serde_json::from_value(d)?),
                (None, None) => (1, 0),
                _ => bail!("child shutter requires both fields"),
            };
            let shutter = Shutter::new(count, angle, ShutterKernel::Box)?;
            let mut local = args.clone();
            local.width = width;
            local.height = height;
            local.edit_rate = None;
            local.at = 0;
            local.shutter = count;
            local.scale = 1;
            let edit = Edit::load(path, &local, width as f32 / height as f32, false, doc)
                .with_context(|| format!("composition {id}"))?;
            let child = Self {
                edit,
                size,
                shutter,
                blurred: count > 1 && angle != 0,
            };
            children.insert(id, Rc::new(RefCell::new(child)));
        }
        Ok(children)
    }
    pub(crate) fn rate(&self) -> FrameRate {
        self.edit.rate
    }
    pub(crate) fn len(&self) -> u64 {
        self.edit.end.into()
    }
    pub(super) fn picture(&mut self, index: u64, renderer: &mut Backend) -> Result<Pixels> {
        ensure!(
            index < self.len(),
            "child frame {index} is outside the composition"
        );
        let [w, h] = self.size;
        let mut frame = Frame::new(w, h)?;
        frame.enable_linear();
        let rate = self.rate();
        let lighting = self.edit.lighting.clone();
        let mut draw = |t, out: &mut Frame| self.edit.render(renderer, t, index, out, 0);
        if self.blurred {
            Exposure::new(&frame, 1)?.try_render(
                &mut frame,
                &lighting,
                self.shutter.samples(rate, index),
                draw,
            )?;
        } else {
            draw(rate.time(index), &mut frame)?;
        }
        let data = frame
            .linear()
            .context("missing child plate")?
            .iter()
            .zip(frame.rgba().as_chunks::<4>().0)
            .map(|(&rgb, rgba)| {
                let a = f32::from(rgba[3]) / 255.;
                (rgb * a).extend(a)
            })
            .collect();
        Ok(Pixels {
            data,
            width: w as usize,
            height: h as usize,
        })
    }
}

/// Map a displayed parent frame to a source timestamp with a single
/// truncation to nanoseconds. Supports fractional holds and reverse.
#[derive(Clone, Copy, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Clock {
    #[serde(default)]
    pub pictures: bool,
    pub first: u32,
    pub speed: (i64, u32),
    pub rate: [u32; 2],
}
impl Clock {
    pub fn time(self, delta: u32) -> Result<Duration> {
        let [n, d] = self.rate;
        FrameRate::new(n, d)?;
        let (step, divisor) = self.speed;
        ensure!(
            divisor != 0 && step.unsigned_abs() <= 64 * u64::from(divisor),
            "invalid plate speed"
        );
        let frames =
            i128::from(self.first) * i128::from(divisor) + i128::from(delta) * i128::from(step);
        let frames = u128::try_from(frames).context("reverse exceeds source start")?;
        let ticks = frames
            .checked_mul(1_000_000_000 * u128::from(d))
            .context("source time overflow")?;
        let ns = ticks / (u128::from(n) * u128::from(divisor));
        Ok(Duration::from_nanos(
            ns.try_into().context("source time overflow")?,
        ))
    }
}

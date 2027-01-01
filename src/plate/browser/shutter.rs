//! Serial, scale-one counterpart of `Exposure` for streamed browser draws.
//! The first completed canvas owns the sums. Further taps share a second
//! canvas, independent of shutter length.

use crate::Frame;
use anyhow::{Result, bail, ensure};

#[derive(Default)]
enum State {
    #[default]
    Empty,
    Gathering {
        sums: Frame,
        weight: f32,
    },
    Ready(Frame),
}

#[derive(Default)]
pub(super) struct Shutter {
    state: State,
    spare: Option<Frame>,
}

impl Shutter {
    /// Beginning another tap keeps unfinished sums only when the dimensions
    /// and display transform still match. Never return an old resolved image.
    pub(super) fn begin(&mut self, compatible: bool) -> Option<Frame> {
        if !compatible {
            *self = Self::default();
        } else if matches!(self.state, State::Ready(_)) {
            self.state = State::Empty;
        }
        self.spare.take()
    }

    pub(super) fn accumulate(&mut self, mut tap: Frame, first: bool, weight: f32) -> Result<()> {
        ensure!(weight > 0. && weight <= 1., "invalid shutter weight");
        // Browser plates have no picking output. During integration, reuse
        // the depth plane as full-precision coverage and restore it on resolve.
        if first {
            for ((rgb, coverage), rgba) in tap
                .linear
                .iter_mut()
                .zip(&mut tap.depth)
                .zip(tap.rgba.as_chunks::<4>().0)
            {
                let alpha = f32::from(rgba[3]) / 255.;
                *coverage = alpha * weight;
                *rgb = (*rgb * alpha) * weight;
            }
            self.state = State::Gathering { sums: tap, weight };
            return Ok(());
        }

        let State::Gathering {
            sums,
            weight: total,
        } = &mut self.state
        else {
            bail!("expected the first shutter tap");
        };
        ensure!(
            (sums.width, sums.height) == (tap.width, tap.height),
            "shutter dimensions changed"
        );
        ensure!(*total + weight <= 1. + 1e-5, "shutter weights exceed one");
        for (((sum, coverage), rgb), rgba) in sums
            .linear
            .iter_mut()
            .zip(&mut sums.depth)
            .zip(&tap.linear)
            .zip(tap.rgba.as_chunks::<4>().0)
        {
            let alpha = f32::from(rgba[3]) / 255.;
            *coverage += alpha * weight;
            *sum += (*rgb * alpha) * weight;
        }
        *total += weight;
        self.spare = Some(tap);
        Ok(())
    }

    pub(super) fn resolve(&mut self) -> Result<()> {
        let mut sums = match std::mem::take(&mut self.state) {
            State::Gathering { sums, weight } if (weight - 1.).abs() <= 1e-5 => sums,
            state => {
                self.state = state;
                bail!("expected a shutter exposure with weights summing to one")
            }
        };
        for ((rgb, coverage), rgba) in sums
            .linear
            .iter_mut()
            .zip(&mut sums.depth)
            .zip(sums.rgba.as_chunks_mut::<4>().0)
        {
            let a = *coverage;
            if a > 0. && (a - 1.).abs() > 1e-5 {
                *rgb /= a;
            }
            rgba[3] = (a * 255.).round() as u8;
            *coverage = f32::INFINITY;
        }
        self.state = State::Ready(sums);
        Ok(())
    }

    pub(super) fn finish(&mut self) -> Result<Frame> {
        match std::mem::take(&mut self.state) {
            State::Ready(image) => Ok(image),
            pending @ State::Gathering { .. } => {
                self.state = pending;
                bail!("resolve the shutter before finishing")
            }
            State::Empty => bail!("missing canvas"),
        }
    }
}

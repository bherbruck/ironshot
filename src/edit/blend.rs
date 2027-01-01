use std::{fmt, str::FromStr};

use glam::Vec3;

use super::{EditError, Frame, Sample, Transition};

/// Bloodshot v1 layer operators. Colour modes use source-over coverage.
/// A matte instead masks the accumulated picture with the source alpha.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Add,
    Difference,
    SoftLight,
    Darken,
    Lighten,
    Matte,
}

impl BlendMode {
    pub const ALL: [Self; 10] = [
        Self::Normal,
        Self::Multiply,
        Self::Screen,
        Self::Overlay,
        Self::Add,
        Self::Difference,
        Self::SoftLight,
        Self::Darken,
        Self::Lighten,
        Self::Matte,
    ];

    /// Canonical v1 project spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Multiply => "multiply",
            Self::Screen => "screen",
            Self::Overlay => "overlay",
            Self::Add => "add",
            Self::Difference => "difference",
            Self::SoftLight => "soft_light",
            Self::Darken => "darken",
            Self::Lighten => "lighten",
            Self::Matte => "matte",
        }
    }

    // Both inputs are straight linear light. Only the three bounded
    // operators clip their inputs, and only inside the overlap.
    fn overlap(self, b: Vec3, s: Vec3) -> Vec3 {
        match self {
            Self::Normal => s,
            Self::Multiply => b * s,
            Self::Add => b + s,
            Self::Difference => (b - s).abs(),
            Self::Darken => b.min(s),
            Self::Lighten => b.max(s),
            Self::Screen | Self::Overlay => {
                let x = b.clamp(Vec3::ZERO, Vec3::ONE);
                let y = s.clamp(Vec3::ZERO, Vec3::ONE);
                let inverse = (Vec3::ONE - x) * (Vec3::ONE - y);
                if self == Self::Screen {
                    Vec3::ONE - inverse
                } else {
                    Vec3::select(
                        x.cmple(Vec3::splat(0.5)),
                        2. * x * y,
                        Vec3::ONE - 2. * inverse,
                    )
                }
            }
            Self::SoftLight => {
                let x = b.clamp(Vec3::ZERO, Vec3::ONE);
                let y = s.clamp(Vec3::ZERO, Vec3::ONE);
                let d = x.map(|v| {
                    if v <= 0.25 {
                        ((16. * v - 12.) * v + 4.) * v
                    } else {
                        v.sqrt()
                    }
                });
                let slope = Vec3::select(y.cmple(Vec3::splat(0.5)), x * (Vec3::ONE - x), d - x);
                x + (2. * y - Vec3::ONE) * slope
            }
            Self::Matte => b,
        }
    }
}

impl fmt::Display for BlendMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BlendMode {
    type Err = EditError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.as_str() == s)
            .ok_or_else(|| EditError::Blend(s.to_owned()))
    }
}

// The two transitioning clips contribute independently against the same
// backdrop. Do not let the second clip blend with the first one's result.
#[derive(Default)]
struct Contribution {
    premul: Vec3,
    alpha: f32,
    removed: f32,
}

fn contribution(
    (frame, sample): &(Frame, Sample),
    i: usize,
    weight: f32,
    backdrop: Vec3,
    coverage: f32,
) -> Contribution {
    let opacity = sample.opacity * weight;
    let mask = f32::from(frame.rgba[i * 4 + 3]) / 255.;
    if sample.blend == BlendMode::Matte {
        return Contribution {
            removed: opacity * (1. - mask),
            ..Default::default()
        };
    }
    let alpha = opacity * mask;
    if alpha == 0. {
        return Contribution::default();
    }
    let source = frame.linear[i];
    let color = if coverage == 0. || sample.blend == BlendMode::Normal {
        source
    } else {
        let overlap = sample.blend.overlap(backdrop, source);
        source * (1. - coverage) + overlap * coverage
    };
    Contribution {
        premul: color * alpha,
        alpha,
        removed: alpha,
    }
}

pub(crate) fn composite(
    out: &mut Frame,
    first: (Frame, Sample),
    second: Option<(Frame, Sample)>,
    transition: Option<(Transition, f32)>,
) {
    let edge = transition.map_or(0, |(_, t)| (out.width as f32 * t).round() as usize);
    for i in 0..out.linear.len() {
        let (p, q, black) = match transition {
            Some((Transition::Dissolve, t)) => (1. - t, t, 0.),
            Some((Transition::Wipe, _)) if i % out.width < edge => (0., 1., 0.),
            Some((Transition::Wipe, _)) => (1., 0., 0.),
            Some((Transition::Black, t)) => (
                (1. - 2. * t).max(0.),
                (2. * t - 1.).max(0.),
                1. - (2. * t - 1.).abs(),
            ),
            // Implicit overlap already has the dissolve weights in Sample.
            _ => (1., 1., 0.),
        };
        let backdrop = out.linear[i];
        let channel = i * 4 + 3;
        let coverage = f32::from(out.rgba[channel]) / 255.;
        let a = contribution(&first, i, p, backdrop, coverage);
        let b = second.as_ref().map_or_else(Contribution::default, |layer| {
            contribution(layer, i, q, backdrop, coverage)
        });
        let removed = a.removed + b.removed + black;
        if removed == 0. {
            continue;
        }
        let kept = coverage * (1. - removed).max(0.);
        let painted = a.alpha + b.alpha;
        let alpha = kept + painted + black;
        out.rgba[channel] = (alpha * 255.).round() as u8;
        if out.rgba[channel] == 0 || black == 1. {
            out.linear[i] = Vec3::ZERO;
            out.ids[i] = 0;
            out.faces[i] = 0;
            out.depth[i] = f32::INFINITY;
            continue;
        }
        if painted == 0. && black == 0. {
            // A partial matte retains the backdrop's straight colour and picks.
            continue;
        }
        out.linear[i] = (backdrop * kept + a.premul + b.premul) / alpha;
        if painted > 0. {
            let winner = second
                .as_ref()
                .filter(|_| b.alpha >= a.alpha)
                .unwrap_or(&first);
            out.ids[i] = winner.0.ids[i];
            out.faces[i] = winner.0.faces[i];
            out.depth[i] = winner.0.depth[i];
        }
    }
}

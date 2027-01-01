use super::{
    Curve,
    layout::{Cluster, Line},
};
use anyhow::{Context, Result, ensure};
use ironshot::glam::{Affine2, Vec2, vec2};
use serde::Deserialize;

#[derive(Default, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Basis {
    #[default]
    Characters,
    CharactersExcludingSpaces,
    Words,
}

#[derive(Default, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shape {
    #[default]
    Square,
    RampUp,
    RampDown,
    Triangle,
    Round,
    Smooth,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Selector {
    basis: Basis,
    shape: Shape,
    start: Option<f32>,
    end: Option<f32>,
    offset: Option<Curve>,
    amount: Option<Curve>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Animator {
    tx: Option<Curve>,
    ty: Option<Curve>,
    scale_x: Option<Curve>,
    scale_y: Option<Curve>,
    rotation: Option<Curve>,
    opacity: Option<Curve>,
    selector: Selector,
}

impl Animator {
    pub fn validate(&self) -> Result<bool> {
        let s = &self.selector;
        let start = s.start.unwrap_or(0.);
        let end = s.end.unwrap_or(1.);
        ensure!(
            0. <= start && start < end && end <= 1.,
            "expected 0 <= selector.start < selector.end <= 1"
        );
        let mut animated = false;
        ensure!(
            [
                &self.tx,
                &self.ty,
                &self.scale_x,
                &self.scale_y,
                &self.rotation,
                &self.opacity
            ]
            .into_iter()
            .any(Option::is_some),
            "animator requires a motion or opacity channel"
        );
        for (name, control, min, max) in [
            ("tx", &self.tx, -1e6, 1e6),
            ("ty", &self.ty, -1e6, 1e6),
            ("scale_x", &self.scale_x, -128., 128.),
            ("scale_y", &self.scale_y, -128., 128.),
            ("rotation", &self.rotation, -360000., 360000.),
            ("opacity", &self.opacity, 0., 1.),
            ("offset", &s.offset, -1., 1.),
            ("amount", &s.amount, 0., 1.),
        ] {
            if let Some(curve) = control {
                curve
                    .validate(min..=max)
                    .with_context(|| format!("animator {name}"))?;
                animated |= matches!(curve, Curve::Keys(_));
            }
        }
        Ok(animated)
    }

    pub fn sample(&self, frame: f64) -> Pose {
        let at =
            |c: &Option<Curve>, default| c.as_ref().map_or(default, |curve| curve.sample(frame));
        let s = &self.selector;
        let offset = at(&s.offset, 0.);
        Pose {
            basis: s.basis,
            shape: s.shape,
            start: s.start.unwrap_or(0.) + offset,
            end: s.end.unwrap_or(1.) + offset,
            amount: at(&s.amount, 1.),
            translation: vec2(at(&self.tx, 0.), at(&self.ty, 0.)),
            scale: vec2(at(&self.scale_x, 1.), at(&self.scale_y, 1.)),
            angle: at(&self.rotation, 0.).to_radians(),
            opacity: at(&self.opacity, 1.),
        }
    }
}

pub(super) struct Pose {
    basis: Basis,
    shape: Shape,
    start: f32,
    end: f32,
    amount: f32,
    translation: Vec2,
    scale: Vec2,
    angle: f32,
    opacity: f32,
}

impl Pose {
    fn weight(&self, c: &Cluster, line: &Line) -> f32 {
        let (rank, count) = match self.basis {
            Basis::Characters => (Some(c.rank), line.clusters.len()),
            Basis::CharactersExcludingSpaces => (c.visible, line.visible),
            Basis::Words => (c.word, line.words),
        };
        let Some(rank) = rank else {
            return 0.;
        };
        let x = rank as f32;
        let low = self.start * count as f32;
        let high = self.end * count as f32;
        let t = if x + 0.5 >= high {
            1.
        } else if x + 0.5 <= low {
            0.
        } else {
            (x + 0.5 - low) / (high - low)
        };
        let weight = match self.shape {
            Shape::Square => ((x + 1.).min(high) - x.max(low)).max(0.),
            Shape::RampUp => t,
            Shape::RampDown => 1. - t,
            Shape::Triangle => 1. - (2. * t - 1.).abs(),
            Shape::Round => 2. * (t * (1. - t)).sqrt(),
            Shape::Smooth => 0.5 - 0.5 * (std::f32::consts::TAU * t).cos(),
        };
        self.amount * weight
    }

    pub fn pose(&self, c: &Cluster, line: &Line) -> (Affine2, f32) {
        let w = self.weight(c, line);
        let pivot = vec2(c.advance * 0.5, 0.);
        let mut transform = Affine2::from_scale_angle_translation(
            Vec2::ONE.lerp(self.scale, w),
            self.angle * w,
            pivot + self.translation * w,
        );
        transform.translation -= transform.matrix2 * pivot;
        (transform, 1. + w * (self.opacity - 1.))
    }
}

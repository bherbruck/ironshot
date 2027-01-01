//! Bloodshot v1 clip-local curves and post-fit placement.

use super::Fit;
use anyhow::{Context, Result, ensure};
use ironshot::glam::{Affine2, Mat2, Vec2, vec2};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};
use std::{collections::BTreeMap, fmt, marker::PhantomData, ops::RangeInclusive};

const MAX_FRAME: i64 = (1 << 53) - 1;
const MAX_KEYS: usize = 65_536;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Ease {
    #[default]
    Linear,
    Hold,
    Smooth,
    Bezier,
}

// Serde's default struct visitor also accepts positional arrays. V1 keys
// and audio tags are objects, including when nested inside an untagged curve.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Object<T>(pub(crate) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Fields<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Fields<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object with named fields")
            }
            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        input.deserialize_map(Fields(PhantomData))
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AudioRange {
    quiet: f64,
    loud: f64,
}

// Omission is optional, but an explicit null is not a valid control.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Key {
    pub(crate) at: i64,
    pub(crate) value: f64,
    #[serde(default)]
    pub(crate) ease: Ease,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) bezier: Option<[f64; 4]>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    audio_range: Option<Object<AudioRange>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub(crate) enum Curve {
    Constant(f64),
    Keys(Vec<Object<Key>>),
}

impl Curve {
    pub(super) fn bounds(&self) -> [f32; 2] {
        match self {
            Self::Constant(n) => [*n as f32; 2],
            Self::Keys(keys) => keys
                .iter()
                .fold([f32::INFINITY, f32::NEG_INFINITY], |[lo, hi], Object(k)| {
                    [lo.min(k.value as f32), hi.max(k.value as f32)]
                }),
        }
    }
    pub(crate) fn validate(&self, range: RangeInclusive<f64>) -> Result<()> {
        let check = |v: f64| -> Result<()> {
            ensure!(range.contains(&v), "expected a value in {range:?}");
            Ok(())
        };
        let keys = match self {
            Self::Constant(v) => return check(*v),
            Self::Keys(keys) => keys,
        };
        ensure!(
            (1..=MAX_KEYS).contains(&keys.len()),
            "expected 1..={MAX_KEYS} keys"
        );
        for (i, Object(k)) in keys.iter().enumerate() {
            ensure!(
                (-MAX_FRAME..=MAX_FRAME).contains(&k.at),
                "key {i} is outside the exact frame range"
            );
            ensure!(
                i == 0 || keys[i - 1].0.at < k.at,
                "key {i} must follow the preceding frame"
            );
            check(k.value).with_context(|| format!("key {i}"))?;
            ensure!(
                (k.ease == Ease::Bezier) == k.bezier.is_some(),
                "key {i} requires bezier controls exactly when ease is bezier"
            );
            if let Some(control) = k.bezier {
                ensure!(
                    control.into_iter().all(|v| (0.0..=1.).contains(&v)),
                    "key {i} bezier controls must be in 0..=1"
                );
            }
            if let Some(Object(audio)) = &k.audio_range {
                ensure!(i == 0, "only the first key can carry audio_range");
                check(audio.quiet).context("audio_range.quiet")?;
                check(audio.loud).context("audio_range.loud")?;
            }
        }
        Ok(())
    }

    // Curves are validated once at clip construction. Keys outside the
    // visible interval are meaningful when trimming or splitting an edit.
    pub(super) fn sample(&self, frame: f64) -> f32 {
        let keys = match self {
            Self::Constant(value) => return *value as f32,
            Self::Keys(keys) => keys,
        };
        let next = keys.partition_point(|Object(k)| k.at as f64 <= frame);
        if next == 0 {
            return keys[0].0.value as f32;
        }
        let left = &keys[next - 1].0;
        if next == keys.len() || left.ease == Ease::Hold || left.at as f64 == frame {
            return left.value as f32;
        }
        let right = &keys[next].0;
        let u = (frame - left.at as f64) / (right.at - left.at) as f64;
        let t = match left.ease {
            Ease::Linear => u,
            Ease::Hold => 0.,
            Ease::Smooth => {
                let x = u as f32;
                f64::from((x * x * (3. - 2. * x)).clamp(0., 1.))
            }
            Ease::Bezier => f64::from(bezier(u as f32, left.bezier.expect("validated bezier key"))),
        };
        (left.value + t * (right.value - left.value)) as f32
    }
}

fn bezier(u: f32, controls: [f64; 4]) -> f32 {
    // X is time. Bisection also handles a stationary tangent in the middle
    // of the curve (x1=1, x2=0) without dividing by its derivative.
    let [x1, y1, x2, y2] = controls.map(|v| f64::from(v as f32));
    let cubic = |a: f64, b: f64, t: f64| {
        let s = 1. - t;
        t * (3. * s * (s * a + t * b) + t * t)
    };
    let u = f64::from(u);
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..52 {
        let mid = (lo + hi) * 0.5;
        let x = cubic(x1, x2, mid);
        if x == u {
            return cubic(y1, y2, mid) as f32;
        }
        if x < u {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    cubic(y1, y2, (lo + hi) * 0.5).clamp(0., 1.) as f32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Channel {
    Tx,
    Ty,
    ScaleX,
    ScaleY,
    Rotation,
    Opacity,
    AnchorX,
    AnchorY,
}

impl Channel {
    fn bounds(self) -> RangeInclusive<f64> {
        match self {
            Self::Tx | Self::Ty | Self::AnchorX | Self::AnchorY => -1_000_000.0..=1_000_000.0,
            Self::ScaleX | Self::ScaleY => -128.0..=128.0,
            Self::Rotation => -360_000.0..=360_000.0,
            Self::Opacity => 0.0..=1.0,
        }
    }
}

/// A sparse map keeps omitted anchors dependent on the clip's actual rectangle.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub(crate) struct Transform(BTreeMap<Channel, Curve>);

impl Transform {
    pub(super) fn has_opacity(&self) -> bool {
        self.0.contains_key(&Channel::Opacity)
    }
    pub(crate) fn validate(&self, duration: u32) -> Result<()> {
        ensure!(duration > 0, "transform requires a nonempty clip");
        for (&channel, curve) in &self.0 {
            curve
                .validate(channel.bounds())
                .with_context(|| format!("transform {channel:?}"))?;
        }
        Ok(())
    }

    fn value(&self, channel: Channel, frame: f64, default: f32) -> f32 {
        self.0
            .get(&channel)
            .map_or(default, |curve| curve.sample(frame))
    }

    /// Multiplies the clip opacity, independently of its source time.
    pub(crate) fn opacity(&self, local_frame: f64) -> f32 {
        self.value(Channel::Opacity, local_frame, 1.)
    }

    /// Map an output pixel center back into the untransformed canvas.
    /// Corner and area describe the destination rect in project pixels.
    pub(crate) fn inverse(
        &self,
        local_frame: f64,
        corner: Vec2,
        area: Vec2,
        _canvas: Vec2,
    ) -> Affine2 {
        use Channel::*;
        if self.0.is_empty() {
            return Affine2::IDENTITY;
        }
        let at = |channel, default| self.value(channel, local_frame, default);
        let translate = vec2(at(Tx, 0.), at(Ty, 0.));
        let rotation = at(Rotation, 0.).to_radians();
        let scale = vec2(at(ScaleX, 1.), at(ScaleY, 1.))
            .map(|v| if v < 0. { v.min(-0.001) } else { v.max(0.001) });
        if scale == Vec2::ONE && rotation == 0. {
            return Affine2::from_translation(-translate);
        }
        let center = corner + area * 0.5;
        let pivot = vec2(at(AnchorX, center.x), at(AnchorY, center.y));
        // Forward order is scale about the anchor, clockwise rotation in
        // y-down pixel space, then translation. Undo in reverse order.
        let matrix = Mat2::from_diagonal(scale.recip()) * Mat2::from_angle(-rotation);
        Affine2::from_mat2_translation(matrix, pivot - matrix * (pivot + translate))
    }
}

/// Display-space alignment of the fitted image inside a fixed crop.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(from = "[Curve;2]")]
pub(crate) struct FitAlign(Option<[Curve; 2]>);

impl From<[Curve; 2]> for FitAlign {
    fn from(value: [Curve; 2]) -> Self {
        Self(Some(value))
    }
}

impl FitAlign {
    pub(crate) fn validate(&self, fit: Fit) -> Result<()> {
        let Some(axes) = &self.0 else {
            return Ok(());
        };
        ensure!(
            !matches!(fit, Fit::Stretch),
            "fit_align requires contain or cover"
        );
        for (i, axis) in axes.iter().enumerate() {
            ensure!(
                !matches!(axis, Curve::Keys(_)) || matches!(fit, Fit::Cover),
                "keyed fit_align requires cover"
            );
            axis.validate(0.0..=1.0)
                .with_context(|| format!("fit_align[{i}]"))?;
        }
        Ok(())
    }
    pub(crate) fn sample(&self, local_frame: f64) -> Vec2 {
        self.0.as_ref().map_or(Vec2::splat(0.5), |[x, y]| {
            vec2(x.sample(local_frame), y.sample(local_frame))
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json, to_value};

    fn transform(value: serde_json::Value) -> Result<Transform> {
        let t: Transform = from_value(value)?;
        t.validate(8)?;
        Ok(t)
    }

    #[test]
    fn signed_keys_sample_endpoints_outgoing_ease_and_fractional_frames() {
        let t = transform(json!({
            "opacity":[
                {"at":-2,"value":0.0,"ease":"hold","audio_range":{"quiet":0,"loud":1}},
                {"at":2,"value":0.5,"ease":"smooth"},
                {"at":6,"value":1.0},
                {"at":10,"value":0.0}
            ]
        }))
        .unwrap();
        for (frame, alpha) in [
            (-6., 0.),
            (1.99, 0.),
            (2., 0.5),
            (3., 0.578125),
            (6., 1.),
            (6.5, 0.875),
            (14., 0.),
        ] {
            assert_eq!(t.opacity(frame), alpha);
        }
        let value = to_value(&t).unwrap();
        assert_eq!(value["opacity"][0]["audio_range"]["loud"], 1.);
        assert_eq!(transform(value).unwrap().opacity(3.), t.opacity(3.));
    }

    #[test]
    fn bezier_inverts_time_even_at_a_stationary_tangent() {
        // x=t^3 so u=1/8 gives t=1/2 and y=1/2.
        let t = transform(json!({"opacity":[
            {"at":0,"value":0,"ease":"bezier","bezier":[0,0,0,1]},
            {"at":8,"value":1}
        ]}))
        .unwrap();
        assert_eq!(t.opacity(1.), 0.5);
        assert_eq!(bezier(0.5, [1., 0., 0., 1.]), 0.5);
        assert!(bezier(0.49999, [1., 0., 0., 1.]) < 0.49);
        assert!(bezier(0.50001, [1., 0., 0., 1.]) > 0.51);
    }

    #[test]
    fn inverse_undoes_clockwise_motion_about_absolute_or_default_pivots() {
        let inverse =
            |t: Transform| t.inverse(2., vec2(50., 30.), vec2(80., 40.), vec2(256., 128.));
        let close = |actual: Vec2, expected| assert!(actual.distance(expected) < 1e-4);
        let a = inverse(
            transform(json!({"tx":10,"ty":5,"rotation":90,"scale_x":2,"scale_y":-3})).unwrap(),
        );
        close(a.transform_point2(vec2(100., 55.)), vec2(90., 50.));
        close(a.transform_point2(vec2(109., 63.)), vec2(94., 53.));
        let b=inverse(transform(json!({"anchor_x":[{"at":0,"value":6},{"at":4,"value":14}],"anchor_y":20,"rotation":90})).unwrap());
        close(b.transform_point2(vec2(7., 22.)), vec2(12., 23.));
        let c = inverse(
            transform(json!({"anchor_x":0,"anchor_y":0,"scale_x":0,"scale_y":-0.0005})).unwrap(),
        );
        close(c.transform_point2(vec2(0.001, 0.002)), vec2(1., -2.));
        assert_eq!(inverse(Transform::default()), Affine2::IDENTITY);
        assert_eq!(
            inverse(transform(json!({"tx":2.5})).unwrap()).translation,
            vec2(-2.5, 0.)
        );
    }

    #[test]
    fn invalid_curves_are_rejected_at_clip_construction() {
        for value in [
            json!({"x":2}),
            json!({"tx":null}),
            json!({"tx":[]}),
            json!({"tx":[[0,1]]}),
            json!({"tx":[{"at":0,"value":0,"audio_range":[0,1]}]}),
            json!({"tx":1000001}),
            json!({"scale_y":-129}),
            json!({"rotation":360001}),
            json!({"opacity":1.01}),
            json!({"tx":[{"at":MAX_FRAME+1,"value":0}]}),
            json!({"tx":[{"at":0,"value":0},{"at":0,"value":1}]}),
            json!({"tx":[{"at":0,"value":0,"ease":"sine"}]}),
            json!({"tx":[{"at":0,"value":0,"ease":"bezier"}]}),
            json!({"tx":[{"at":0,"value":0,"ease":"bezier","bezier":[0,0,1,2]}]}),
            json!({"tx":[{"at":0,"value":0,"bezier":[0,0,1,1]}]}),
            json!({"tx":[{"at":0,"value":0,"bezier":null}]}),
            json!({"tx":[{"at":0,"value":0},{"at":1,"value":1,"audio_range":{"quiet":0,"loud":1}}]}),
        ] {
            assert!(transform(value.clone()).is_err(), "{value}");
        }
        assert!(Transform::default().validate(0).is_err());
    }

    #[test]
    fn cover_accepts_keyed_alignment_and_contain_accepts_static_axes() {
        let default = FitAlign::default();
        assert_eq!(default.sample(4.), Vec2::splat(0.5));
        default.validate(Fit::Stretch).unwrap();
        let align: FitAlign =
            from_value(json!([[{"at":-1,"value":0},{"at":3,"value":1}],0.25])).unwrap();
        assert!(align.validate(Fit::Contain).is_err());
        align.validate(Fit::Cover).unwrap();
        assert_eq!(align.sample(1.), vec2(0.5, 0.25));
        let static_align: FitAlign = from_value(json!([0., 1.])).unwrap();
        static_align.validate(Fit::Contain).unwrap();
        assert!(static_align.validate(Fit::Stretch).is_err());
        let invalid: FitAlign = from_value(json!([0., 1.01])).unwrap();
        assert!(invalid.validate(Fit::Cover).is_err());
    }
}

//! Forward projection of points in a validated v1 document. The render path
//! applies the inverse transform to pixel centers. Samples use pixel edges.
use crate::plate::transform::Curve;
use anyhow::{Context, Result, ensure};
use ironshot::glam::{Affine2, DMat2, DVec2, Mat2, Vec2, dvec2, vec2};
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Copy)]
struct Rect {
    origin: DVec2,
    size: DVec2,
}

impl Rect {
    fn canvas(size: [u32; 2]) -> Result<Self> {
        ensure!(!size.contains(&0), "expected nonempty canvas");
        Ok(Self {
            origin: DVec2::ZERO,
            size: DVec2::from_array(size.map(f64::from)),
        })
    }

    fn clip(self, clip: &Value) -> Result<Self> {
        let Some(rect) = clip.get("rect") else {
            return Ok(self);
        };
        let [x, y, width, height] = <[f64; 4]>::deserialize(rect)?;
        ensure!(width > 0. && height > 0., "invalid clip rectangle");
        Ok(Self {
            origin: dvec2(x, y),
            size: dvec2(width, height),
        })
    }

    fn contains(self, point: DVec2) -> bool {
        point.cmpge(self.origin).all() && point.cmple(self.origin + self.size).all()
    }
}

// The caller validates key ordering and ranges once. Retain just the segment
// bracketing this frame, even for full-length tracking or audio curves.
fn sample(control: &Value, frame: f64) -> Result<f32> {
    if let Some(value) = control.as_f64() {
        return Ok(value as f32);
    }
    let keys = control
        .as_array()
        .filter(|keys| !keys.is_empty())
        .context("empty curve")?;
    let next = keys.partition_point(|key| key["at"].as_f64().is_some_and(|at| at <= frame));
    let segment = &keys[next.saturating_sub(1)..(next + 1).min(keys.len())];
    let pair = segment
        .iter()
        .map(Deserialize::deserialize)
        .collect::<serde_json::Result<_>>()?;
    let curve = Curve::Keys(pair);
    curve.validate(f64::MIN..=f64::MAX)?;
    Ok(curve.sample(frame))
}

struct Pose {
    pivot: Vec2,
    moved: Vec2,
    rotation: Mat2,
    scale: Vec2,
}

impl Pose {
    fn at(layer: &Value, rect: Rect, frame: f64) -> Result<Self> {
        let value = |name: &str, default: f32| {
            layer["transform"]
                .get(name)
                .map_or(Ok(default), |keys| sample(keys, frame))
        };
        let center = (rect.origin + rect.size * 0.5).as_vec2();
        let pivot = vec2(value("anchor_x", center.x)?, value("anchor_y", center.y)?);
        let moved = pivot + vec2(value("tx", 0.)?, value("ty", 0.)?);
        let scale = vec2(value("scale_x", 1.)?, value("scale_y", 1.)?);
        let radians = value("rotation", 0.)?.to_radians();
        // The v1 pose clock rounds the angle before taking sine and cosine.
        let (s, c) = f64::from(radians).sin_cos();
        let rotation = Mat2::from_cols(vec2(c as f32, s as f32), vec2(-s as f32, c as f32));
        Ok(Self {
            pivot,
            moved,
            rotation,
            scale,
        })
    }

    fn under(&self, parent: Affine2) -> Result<Affine2> {
        let basis = parent.matrix2 * self.rotation;
        let matrix = Mat2::from_cols(basis.x_axis * self.scale.x, basis.y_axis * self.scale.y);
        let offset = parent.matrix2 * self.moved - matrix * self.pivot;
        let world = Affine2::from_mat2_translation(matrix, parent.translation + offset);
        ensure!(world.is_finite(), "non-finite world transform");
        Ok(world)
    }
}

fn parents(
    doc: &Value,
    clip: &Value,
    canvas: Rect,
    frame: f64,
    isolate: bool,
) -> Result<(Affine2, Affine2)> {
    let mut ancestors = Vec::new();
    let mut parent = clip["parent"].as_str();
    while let Some(name) = parent {
        ensure!(ancestors.len() < 64, "group cycle or more than 64 parents");
        let group = doc["groups"].get(name).context("unknown parent group")?;
        ancestors.push(group);
        parent = group["parent"].as_str();
    }
    let mut outer = Affine2::IDENTITY;
    let mut inner = Affine2::IDENTITY;
    for group in ancestors.into_iter().rev() {
        inner = Pose::at(group, canvas, frame)?.under(inner)?;
        if isolate && group["isolate"] == true {
            outer = inner;
            inner = Affine2::IDENTITY;
        }
    }
    Ok((outer, inner))
}

/// Pin coordinates are already in canvas pixels. Apply the authored world
/// transform directly, without image fitting or the unparented scale floor.
pub(super) fn transform(
    doc: &Value,
    clip: &Value,
    frame: i64,
    point: [f64; 2],
) -> Result<[f64; 2]> {
    let canvas = Rect::canvas(<[u32; 2]>::deserialize(&doc["size"])?)?;
    let (_, parent) = parents(doc, clip, canvas, frame as f64, false)?;
    let local = frame as f64 - clip["at"].as_f64().unwrap_or(0.);
    let world = if clip["transform"]
        .as_object()
        .is_some_and(|map| !map.is_empty())
    {
        Pose::at(clip, canvas.clip(clip)?, local)?.under(parent)?
    } else {
        parent
    };
    let p = world.matrix2.as_dmat2() * DVec2::from_array(point) + world.translation.as_dvec2();
    ensure!(p.is_finite(), "invalid projected pin");
    Ok(p.to_array())
}

fn placement(
    doc: &Value,
    clip: &Value,
    rect: Rect,
    source: [u32; 2],
    local: f64,
) -> Result<(Rect, Rect)> {
    let kind = clip["src"]
        .as_str()
        .and_then(|name| doc["media"][name]["type"].as_str());
    let fit = clip["fit"].as_str().unwrap_or("contain");
    if fit == "stretch" || matches!(kind, Some("solid" | "text" | "gradient" | "path")) {
        return Ok((rect, rect));
    }
    ensure!(matches!(fit, "contain" | "cover"), "invalid image fit");
    let source = Rect::canvas(source)?.size;
    let cover = fit == "cover";
    let ratio = rect.size / source;
    let extent = source
        * if cover {
            ratio.max_element()
        } else {
            ratio.min_element()
        };
    let mut image = Rect {
        origin: rect.origin + (rect.size - extent) * 0.5,
        size: extent,
    };

    // Centered fits use the exact aspect ratio. Aligning a static image
    // snaps to whole pixels, whereas a moving cover pan keeps subpixels.
    let axis = usize::from((source.x * rect.size.y > source.y * rect.size.x) != cover);
    let other = 1 - axis;
    if source.x * rect.size.y != source.y * rect.size.x
        && let Some(control) = clip["fit_align"].get(axis)
    {
        let keys = control.as_array();
        let first = keys
            .and_then(|values| values.first())
            .map_or(control, |key| &key["value"])
            .as_f64()
            .context("invalid fit alignment")?;
        let moving = keys.is_some_and(|values| {
            values
                .iter()
                .any(|key| key["value"].as_f64() != Some(first))
        });
        let span = source[axis] * rect.size[other] / source[other];
        if moving {
            let align = sample(control, local)?;
            let width = span as f32;
            let offset = ((f64::from(width) - rect.size[axis]) * f64::from(align)) as f32;
            image = rect;
            image.size[axis] = f64::from(width);
            image.origin[axis] = f64::from(rect.origin[axis] as f32 - offset);
        } else if first != 0.5 {
            image = rect;
            image.size[axis] = span.round().max(1.);
            image.origin[axis] += ((rect.size[axis] - image.size[axis]) * first).round_ties_even();
        }
    }
    Ok((image, if cover { rect } else { image }))
}

pub(super) struct Projection {
    rect: Rect,
    canvas: DVec2,
    image: Rect,
    visible: Rect,
    origin: DVec2,
    basis: DMat2,
}

pub(super) fn project(
    doc: &Value,
    clip: &Value,
    size: [u32; 2],
    source: [u32; 2],
    frame: u32,
) -> Result<Projection> {
    let canvas = Rect::canvas(size)?;
    let rect = canvas.clip(clip)?;
    let frame = f64::from(frame);
    let local = frame - clip["at"].as_f64().unwrap_or(0.);
    let (image, visible) = placement(doc, clip, rect, source, local)?;
    let (outer, inner) = parents(doc, clip, canvas, frame, true)?;
    let mut pose = Pose::at(clip, rect, local)?;
    if inner == Affine2::IDENTITY {
        pose.scale = pose
            .scale
            .map(|v| if v < 0. { v.min(-0.001) } else { v.max(0.001) });
    }
    let parent = outer * inner;
    let (origin, basis) = if parent == Affine2::IDENTITY {
        let basis = pose.rotation.as_dmat2() * DMat2::from_diagonal(pose.scale.as_dvec2());
        let origin = pose.moved.as_dvec2() + basis * (rect.origin - pose.pivot.as_dvec2());
        (origin, basis)
    } else {
        // Grouped poses are rounded at corner positions in the source format.
        let world = pose.under(parent)?;
        let point = |p: DVec2| world.transform_point2(p.as_vec2()).as_dvec2();
        let origin = point(rect.origin);
        let u = (point(rect.origin + DVec2::X * rect.size.x) - origin) / rect.size.x;
        let v = (point(rect.origin + DVec2::Y * rect.size.y) - origin) / rect.size.y;
        (origin, DMat2::from_cols(u, v))
    };
    ensure!(
        origin.is_finite() && basis.is_finite(),
        "non-finite projector"
    );
    Ok(Projection {
        rect,
        canvas: canvas.size,
        image,
        visible,
        origin,
        basis,
    })
}

impl Projection {
    fn point(&self, p: DVec2) -> DVec2 {
        self.origin + self.basis * (p - self.rect.origin)
    }

    /// The third column reports fitting/cropping only. A transformed point
    /// outside the canvas may still lie inside the clip's source rectangle.
    pub(super) fn uv(&self, u: f64, v: f64) -> (f64, f64, bool) {
        let p = self.image.origin + self.image.size * dvec2(u, v);
        let screen = self.point(p);
        (screen.x, screen.y, self.visible.contains(p))
    }

    pub(super) fn inside(&self, child: &Self, u: f64, v: f64) -> (f64, f64, bool) {
        let (x, y, inner) = child.uv(u, v);
        let (x, y, outer) = self.uv(x / child.canvas.x, y / child.canvas.y);
        (x, y, inner && outer)
    }

    /// Minimum signed distance from all four canvas corners to the inward
    /// half-planes of the visible quad. Mirroring reverses the winding.
    pub(super) fn margin(&self) -> Option<f64> {
        let start = self.point(self.visible.origin);
        let u = self.basis.x_axis * self.visible.size.x;
        let v = self.basis.y_axis * self.visible.size.y;
        let det = u.perp_dot(v);
        if det == 0. {
            return None;
        }
        let quad = [start, start + u, start + u + v, start + v];
        let screen = [
            DVec2::ZERO,
            DVec2::X * self.canvas.x,
            self.canvas,
            DVec2::Y * self.canvas.y,
        ];
        let mut margin = f64::INFINITY;
        for (i, a) in quad.into_iter().enumerate() {
            let edge = quad[(i + 1) % 4] - a;
            let length = edge.x.hypot(edge.y);
            if length == 0. {
                return None;
            }
            for corner in screen {
                margin = margin.min(det.signum() * edge.perp_dot(corner - a) / length);
            }
        }
        margin.is_finite().then_some(margin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn letterbox_cover_and_off_canvas_status() -> Result<()> {
        let doc = json!({});
        let p = project(&doc, &json!({}), [200, 100], [100, 100], 0)?;
        assert_eq!(p.uv(0., 0.5), (50., 50., true));
        assert_eq!(p.margin(), Some(-50.));
        let clip = json!({"fit":"cover","transform":{"tx":200}});
        let p = project(&doc, &clip, [200, 100], [100, 100], 0)?;
        assert_eq!(p.uv(0., 0.), (200., -50., false));
        assert_eq!(p.uv(1., 0.25), (400., 0., true));
        assert_eq!(p.margin(), Some(-200.));
        Ok(())
    }

    #[test]
    fn static_alignment_rounds_even_but_keyed_pan_keeps_subpixels() -> Result<()> {
        let fixed = json!({"fit":"cover","fit_align":[0.25,0.5]});
        let moving = json!({"fit":"cover","at":5,
            "fit_align":[[{"at":0,"value":0},{"at":4,"value":1}],0.5]});
        let project_at = |clip| project(&Value::Null, clip, [100, 100], [102, 100], 6);
        assert_eq!(project_at(&fixed)?.uv(0., 0.), (0., 0., true));
        assert_eq!(project_at(&moving)?.uv(0., 0.), (-0.5, 0., false));
        Ok(())
    }

    #[test]
    fn nested_composition_keeps_child_and_outer_crops() -> Result<()> {
        let cover = json!({"fit":"cover"});
        let outer = project(&Value::Null, &cover, [100, 100], [200, 100], 0)?;
        let child = project(&Value::Null, &cover, [200, 100], [100, 100], 0)?;
        assert_eq!(outer.inside(&child, 0.5, 0.5), (50., 50., true));
        assert_eq!(outer.inside(&child, 0.5, 0.), (50., -50., false));
        assert_eq!(outer.inside(&child, 0., 0.5), (-50., 50., false));
        assert_eq!(outer.margin(), Some(0.));
        Ok(())
    }

    #[test]
    fn ancestors_use_project_time_and_pins_skip_fitting() -> Result<()> {
        let doc = json!({"size":[200,100],"groups":{
            "root":{"transform":{"tx":[{"at":0,"value":0},{"at":10,"value":100}]}},
            "iso":{"isolate":true,"parent":"root","transform":{"scale_x":-1}}
        }});
        let clip = json!({"parent":"iso","at":4,"rect":[20,10,80,40],
            "transform":{"tx":[{"at":0,"value":0},{"at":4,"value":8}]}});
        let p = project(&doc, &clip, [200, 100], [40, 40], 6)?;
        // Fitted origin is (40,10). Translate by 4, mirror about 100, add 60.
        assert_eq!(p.uv(0., 0.), (216., 10., true));
        assert_eq!(transform(&doc, &clip, 6, [20., 10.])?, [236., 10.]);
        Ok(())
    }

    #[test]
    fn bezier_card_matches_bloodshot_motion_study() -> Result<()> {
        // Reference from project sample motion.json --clip card0 --uv 0.125 0.75.
        let clip = json!({"rect":[96,40,768,460],"transform":{
            "scale_x":0.88,"scale_y":0.88,"rotation":-3,
            "tx":[{"at":30,"value":-704,"ease":"bezier","bezier":[0.55,0,0.16,1]},
                  {"at":48,"value":-1408}]
        }});
        let pose = project(&Value::Null, &clip, [960, 540], [768, 460], 38)?;
        let (x, y, visible) = pose.uv(0.125, 0.75);
        assert!(visible);
        assert!((x + 929.5205058943072).abs() < 1e-4);
        assert!((y - 384.3253312639468).abs() < 1e-4);
        assert!((pose.margin().unwrap() + 1315.6850360598144).abs() < 1e-4);
        Ok(())
    }

    #[test]
    fn signed_margin_handles_rotation_reflection_and_degenerate_groups() -> Result<()> {
        let doc = json!({"groups":{"flat":{"transform":{"scale_x":0}}}});
        let at = |clip: &Value| project(&doc, clip, [100, 100], [100, 100], 0);
        let mirrored = at(&json!({"transform":{"scale_x":-2,"scale_y":2}}))?;
        assert_eq!(mirrored.margin(), Some(50.));
        let turn = at(&json!({"transform":{"rotation":45}}))?;
        let expected = 50. * (1. - std::f64::consts::SQRT_2);
        assert!((turn.margin().unwrap() - expected).abs() < 1e-5);
        assert_eq!(at(&json!({"parent":"flat"}))?.margin(), None);
        Ok(())
    }
}

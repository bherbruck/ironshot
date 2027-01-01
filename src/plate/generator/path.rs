use super::{Curve, Surface, color, fields, number, stroke};
use anyhow::{Context, Result, bail, ensure};
use ironshot::glam::{DVec2, Vec2, Vec4};
use serde_json::Value;
use tiny_skia::{FillRule, LineCap, LineJoin, Mask, PathBuilder, Stroke, Transform};

const LIMIT: f64 = 65536.;

pub(super) struct Path {
    viewbox: Vec2,
    fill: Vec4,
    stroke: Vec4,
    width: f32,
    start: Curve,
    end: Curve,
    poses: Vec<Pose>,
}

struct Pose {
    frame: i64,
    commands: Vec<Command>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Move,
    Line,
    Cubic,
    Close,
}

struct Command {
    kind: Kind,
    points: [DVec2; 3],
}

fn trim(v: &Value, name: &str, default: f64) -> Result<Curve> {
    let Some(val) = v.get(name) else {
        return Ok(Curve::Constant(default));
    };
    ensure!(
        val.as_array().is_none_or(|a| a.len() <= 4096),
        "{name} exceeds 4096 keys"
    );
    let curve: Curve =
        serde_json::from_value(val.clone()).with_context(|| format!("invalid {name}"))?;
    curve
        .validate(0. ..=100.)
        .with_context(|| format!("invalid {name}"))?;
    Ok(curve)
}

fn commands(rows: &Value, fill: bool, stroke: bool) -> Result<Vec<Command>> {
    let rows = rows.as_array().context("path commands must be an array")?;
    ensure!(
        (1..=256).contains(&rows.len()),
        "expected 1..256 path commands"
    );
    let mut out = Vec::with_capacity(rows.len());
    let mut origin = None;
    let mut drawn = false;
    let mut contours = 0;
    let mut cost = 0;
    for (i, row) in rows.iter().enumerate() {
        let row = row.as_array().context("expected path command array")?;
        let (kind, n) = match row.first().and_then(Value::as_str) {
            Some("M") => (Kind::Move, 1),
            Some("L") => (Kind::Line, 1),
            Some("C") => (Kind::Cubic, 3),
            Some("Z") => (Kind::Close, 0),
            _ => bail!("commands[{i}] expected M, L, C or Z"),
        };
        ensure!(
            row.len() == 1 + 2 * n,
            "wrong coordinate count at commands[{i}]"
        );
        let mut points = [DVec2::ZERO; 3];
        for (p, xy) in points.iter_mut().zip(row[1..].as_chunks::<2>().0) {
            let coord = |s: &Value| {
                s.as_f64()
                    .filter(|x| x.abs() <= LIMIT)
                    .context("path coordinates must fit +/-65536")
            };
            *p = DVec2::new(coord(&xy[0])?, coord(&xy[1])?);
        }
        if kind == Kind::Move {
            ensure!(origin.is_none() || drawn, "empty path contour");
            ensure!(!fill || origin.is_none(), "close filled contours with Z");
            contours += 1;
            ensure!(contours <= 64, "path exceeds 64 contours");
            origin = Some(points[0]);
            drawn = false;
        } else {
            let start = origin.context("start each contour with M")?;
            if kind == Kind::Close {
                ensure!(drawn, "empty path contour");
                origin = None;
            } else {
                drawn |= points[..n].iter().any(|&p| p != start);
            }
            cost += if kind == Kind::Cubic { 6 } else { 1 };
            ensure!(!stroke || cost <= 384, "path exceeds 384 stroke primitives");
        }
        out.push(Command { kind, points });
    }
    ensure!(origin.is_none() || drawn, "empty path contour");
    ensure!(!fill || origin.is_none(), "close filled contours with Z");
    Ok(out)
}

// For each directed edge, the signed area to each other vertex is a
// quadratic Bernstein polynomial in time. Test its minimum over the entire
// interval, allowing for quantization in the original and fitted polygons.
fn convex(a: &[Command], b: &[Command], fit: Option<f64>) -> Result<()> {
    let n = a.len() - 1;
    let at = |i: usize| a[i].points[0];
    let bt = |i: usize| b[i].points[0];
    let sign = (at(1) - at(0)).perp_dot(at(2) - at(0)).signum();
    let eps = a
        .iter()
        .chain(b)
        .map(|c| c.points[0].abs().max_element())
        .fold(1., f64::max)
        / 4194304.;
    let scale = fit.unwrap_or(1.);
    for i in 0..n {
        let k = (i + 1) % n;
        let u = (at(k) - at(i)) * scale;
        let v = (bt(k) - bt(i)) * scale;
        for j in 0..n {
            if j == i || j == k {
                continue;
            }
            let p = (at(j) - at(i)) * scale;
            let q = (bt(j) - bt(i)) * scale;
            let span = (u.abs() + p.abs())
                .element_sum()
                .max((v.abs() + q.abs()).element_sum());
            let margin = if fit.is_some() {
                (span + 1.) * 3. / 32.
            } else {
                eps * (span + 2. * eps)
            };
            let first = sign * u.perp_dot(p) - margin;
            let mixed = sign * 0.5 * (u.perp_dot(q) + v.perp_dot(p)) - margin;
            let last = sign * v.perp_dot(q) - margin;
            ensure!(
                first > 0. && last > 0. && (mixed >= 0. || mixed * mixed < first * last),
                "animated fill must remain strictly convex between keys"
            );
        }
    }
    Ok(())
}

impl Path {
    pub(super) fn parse(v: &Value) -> Result<Self> {
        fields(
            v,
            &[
                "type",
                "viewbox",
                "fill",
                "stroke",
                "stroke_width",
                "trim_start",
                "trim_end",
                "commands",
            ],
        )?;
        let size: [f64; 2] = serde_json::from_value(v["viewbox"].clone())
            .context("expected path viewbox [width,height]")?;
        ensure!(
            size.iter().all(|x| (1. ..=LIMIT).contains(x)),
            "path viewbox out of range"
        );
        let fill = color(v, "fill", Some(Vec4::ZERO))?;
        let stroke = color(v, "stroke", Some(Vec4::ZERO))?;
        let (f, s) = (fill.w > 0., stroke.w > 0.);
        ensure!(f || s, "expected a visible fill or stroke");
        ensure!(
            !(f && s && stroke.w < 1.),
            "put a translucent stroke over a fill in a separate clip"
        );
        let width = number(v, "stroke_width", 0., 0., LIMIT)? as f32;
        if s {
            ensure!(width > 0., "expected positive stroke_width");
        } else {
            ensure!(
                ["stroke_width", "trim_start", "trim_end"]
                    .iter()
                    .all(|&key| v.get(key).is_none()),
                "stroke width and trim require a visible stroke"
            );
        }
        let raw = &v["commands"];
        let mut poses: Vec<Pose> = Vec::new();
        if raw.get(0).is_some_and(Value::is_object) {
            ensure!(
                v.get("stroke").is_none() || v.get("fill").is_none(),
                "animated paths require one paint"
            );
            let keys = raw.as_array().context("expected command keys")?;
            ensure!(
                (2..=16).contains(&keys.len()),
                "expected 2..16 command keys"
            );
            for key in keys {
                fields(key, &["at", "value"])?;
                let frame = key["at"]
                    .as_i64()
                    .filter(|t| t.unsigned_abs() < (1 << 53))
                    .context("expected a safe integer path frame")?;
                let c = commands(&key["value"], f, s)?;
                ensure!(
                    c.len() * keys.len() <= 1024,
                    "animated path exceeds 1024 commands"
                );
                if let Some(prev) = poses.last() {
                    ensure!(prev.frame < frame, "path key times must increase");
                    ensure!(
                        prev.commands
                            .iter()
                            .map(|x| x.kind)
                            .eq(c.iter().map(|x| x.kind)),
                        "path command count and order must match"
                    );
                    if f {
                        convex(&prev.commands, &c, None)?;
                    }
                } else if f {
                    ensure!(
                        c.len() >= 4
                            && c.last().is_some_and(|x| x.kind == Kind::Close)
                            && c[1..c.len() - 1].iter().all(|x| x.kind == Kind::Line),
                        "animated fill requires one closed polygon"
                    );
                }
                poses.push(Pose { frame, commands: c });
            }
        } else {
            poses.push(Pose {
                frame: 0,
                commands: commands(raw, f, s)?,
            });
        }
        Ok(Self {
            viewbox: DVec2::from_array(size).as_vec2(),
            fill,
            stroke,
            width,
            start: trim(v, "trim_start", 0.)?,
            end: trim(v, "trim_end", 100.)?,
            poses,
        })
    }

    fn outline(&self, frame: f64, scale: f32, offset: Vec2) -> Result<Option<tiny_skia::Path>> {
        if self.fill.w > 0. {
            for pair in self.poses.windows(2) {
                convex(&pair[0].commands, &pair[1].commands, Some(scale as f64))?;
            }
        }
        let fit = |p: DVec2| p.as_vec2() * scale + offset;
        for pose in &self.poses {
            ensure!(
                pose.commands
                    .iter()
                    .flat_map(|c| c.points)
                    .all(|p| fit(p).abs().max_element() <= 65536.),
                "path coordinates after fit exceed +/-65536"
            );
        }
        let right = self.poses.partition_point(|p| p.frame as f64 <= frame);
        let a = &self.poses[right.saturating_sub(1)];
        let b = &self.poses[right.min(self.poses.len() - 1)];
        let t = if b.frame == a.frame {
            0.
        } else {
            ((frame - a.frame as f64) / (b.frame - a.frame) as f64) as f32
        };
        let mut out = PathBuilder::new();
        for (start, end) in a.commands.iter().zip(&b.commands) {
            let [p, q, r] =
                std::array::from_fn(|i| fit(start.points[i]).lerp(fit(end.points[i]), t));
            match start.kind {
                Kind::Move => out.move_to(p.x, p.y),
                Kind::Line => out.line_to(p.x, p.y),
                Kind::Cubic => out.cubic_to(p.x, p.y, q.x, q.y, r.x, r.y),
                Kind::Close => out.close(),
            }
        }
        Ok(out.finish())
    }

    pub(super) fn draw(&self, surface: &mut Surface, frame: f64) -> Result<()> {
        let scale = (surface.rect / self.viewbox).min_element();
        let offset = (surface.rect - self.viewbox * scale) * 0.5;
        let width = self.width * scale;
        ensure!(
            self.stroke.w == 0. || (width > 0. && width <= 512.),
            "path stroke_width must fit 0..512 pixels"
        );
        let Some(shape) = self.outline(frame, scale, offset)? else {
            return Ok(());
        };
        if self.fill.w > 0. {
            paint(surface, &shape, self.fill)?;
        }
        if self.stroke.w > 0. {
            let a = self.start.sample(frame);
            let b = self.end.sample(frame);
            if a == b {
                return Ok(());
            }
            let truncated;
            let path = if a.min(b) == 0. && a.max(b) == 100. {
                &shape
            } else {
                truncated = stroke::trim(&shape, a.min(b), a.max(b));
                let Some(p) = &truncated else {
                    return Ok(());
                };
                p
            };
            let style = Stroke {
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            };
            if let Some(p) = path.stroke(&style, surface.scale.max_element().max(1.)) {
                paint(surface, &p, self.stroke)?;
            }
        }
        Ok(())
    }
}

fn paint(s: &mut Surface, p: &tiny_skia::Path, ink: Vec4) -> Result<()> {
    let mut mask = Mask::new(s.pixels.width as u32, s.pixels.height as u32)
        .context("invalid path mask size")?;
    let transform = Transform::from_row(s.scale.x, 0., 0., s.scale.y, s.origin.x, s.origin.y);
    mask.fill_path(p, FillRule::Winding, true, transform);
    for (dst, &alpha) in s.pixels.data.iter_mut().zip(mask.data()) {
        if alpha != 0 {
            let src = ink * (alpha as f32 / 255.);
            *dst = src + *dst * (1. - src.w);
        }
    }
    Ok(())
}

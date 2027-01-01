//! Open, fitted baselines for a single shaped line.
use super::{Curve, Line};
use anyhow::{Context, Result, ensure};
use ironshot::glam::{Affine2, DVec2, Mat2, Vec2};
use serde_json::Value;

pub(super) struct Guide {
    viewbox: Vec2,
    keys: Vec<Key>,
    offset: Curve,
    progress: Option<Curve>,
    widest: f32,
    floor: f64,
    span: f64,
    step: f64,
}

struct Key {
    at: f64,
    curves: Vec<Cubic>,
}

#[derive(Clone, Copy)]
struct Cubic([DVec2; 4]);

impl Cubic {
    fn mix(self, other: Self, u: f64) -> Self {
        Self(std::array::from_fn(|i| self.0[i].lerp(other.0[i], u)))
    }

    fn point(self, t: f64) -> DVec2 {
        let [a, b, c, d] = self.0;
        let s = 1. - t;
        a * s * s * s + (b * s + c * t) * (3. * s * t) + d * t * t * t
    }

    fn velocity(self, t: f64) -> DVec2 {
        let [a, b, c, d] = self.0;
        let s = 1. - t;
        ((b - a) * s * s + (c - b) * (2. * s * t) + (d - c) * t * t) * 3.
    }

    // Five-point Gauss quadrature on a short parameter interval.
    fn length(self, a: f64, b: f64) -> f64 {
        let mid = (a + b) * 0.5;
        let r = (b - a) * 0.5;
        let speed = |t| self.velocity(t).length();
        let pair = |u: f64| speed(mid - r * u) + speed(mid + r * u);
        r * (speed(mid) * 0.568888888888889
            + pair(0.538469310105683) * 0.478628670499366
            + pair(0.906179845938664) * 0.236926885056189)
    }

    // Under a linear morph each chord vector traces a segment. Distances
    // from zero to these segments bound arc length at every intermediate time.
    fn floor(self, other: Self) -> f64 {
        let chord = |c: Self, i: i32| c.point(f64::from(i + 1) / 32.) - c.point(f64::from(i) / 32.);
        (0..32)
            .map(|i| {
                let a = chord(self, i);
                let delta = chord(other, i) - a;
                let u = if delta == DVec2::ZERO {
                    0.
                } else {
                    (-a.dot(delta) / delta.length_squared()).clamp(0., 1.)
                };
                (a + delta * u).length()
            })
            .sum()
    }
}

impl Guide {
    pub(super) fn parse(
        source: &Value,
        offset: Option<Curve>,
        progress: Option<Curve>,
        line: &Line,
        gaps: [f32; 2],
    ) -> Result<Self> {
        ensure!(source["type"] == "path", "text_path requires a path source");
        // The path renderer owns command arity, topology, ranges and paint validation.
        super::super::generator::validate(source).context("invalid text_path")?;
        let viewbox = Vec2::from_array(serde_json::from_value(source["viewbox"].clone())?);
        let offset = offset.unwrap_or(Curve::Constant(0.));
        offset.validate(-65536.0..=65536.).context("path_offset")?;
        let raw = &source["commands"];
        let live = raw[0].is_object();
        if let Some(c) = &progress {
            ensure!(live, "path_progress requires an animated text_path");
            ensure!(
                !matches!(c, Curve::Keys(keys) if keys.len() > 4096),
                "path_progress exceeds 4096 keys"
            );
            c.validate(0.0..=100.).context("path_progress")?;
        }
        let mut step = f64::INFINITY;
        let mut parse = |rows: &Value, at: f64| -> Result<Key> {
            let rows = rows.as_array().context("missing guide commands")?;
            let point = |r: &Value, i: usize| -> Result<_> {
                Ok(DVec2::new(
                    r[i].as_f64().context("missing x")?,
                    r[i + 1].as_f64().context("missing y")?,
                ))
            };
            let mut p = point(&rows[0], 1)?;
            let mut curves = Vec::new();
            for row in &rows[1..] {
                let linear = row[0] == "L";
                ensure!(linear || row[0] == "C", "text_path needs one open contour");
                let q = point(row, 1)?;
                let points = if linear {
                    [p, p.lerp(q, 1. / 3.), p.lerp(q, 2. / 3.), q]
                } else {
                    [p, q, point(row, 3)?, point(row, 5)?]
                };
                ensure!(
                    points.iter().any(|&x| x != p),
                    "zero-length text_path segment"
                );
                if live {
                    let mut check = |delta: DVec2| -> Result<()> {
                        ensure!(
                            delta.x > 0. && delta.y.abs() <= delta.x,
                            "animated text_path controls must advance within 45 degrees"
                        );
                        step = step.min(delta.x);
                        Ok(())
                    };
                    if linear {
                        check(q - p)?;
                    } else {
                        for edge in points.windows(2) {
                            check(edge[1] - edge[0])?;
                        }
                    }
                }
                p = points[3];
                curves.push(Cubic(points));
            }
            ensure!(!curves.is_empty(), "empty text_path");
            Ok(Key { at, curves })
        };
        let keys = if live {
            raw.as_array()
                .context("missing path keys")?
                .iter()
                .map(|k| parse(&k["value"], k["at"].as_f64().context("missing path time")?))
                .collect::<Result<Vec<_>>>()?
        } else {
            vec![parse(raw, 0.)?]
        };
        let floor = keys
            .windows(2)
            .map(|pair| {
                pair[0]
                    .curves
                    .iter()
                    .zip(&pair[1].curves)
                    .map(|(&a, &b)| a.floor(b))
                    .sum::<f64>()
            })
            .fold(f64::INFINITY, f64::min);
        let [a, b] = gaps.map(|g| line.span(g).1);
        let span = keys
            .iter()
            .map(|k| k.curves[k.curves.len() - 1].0[3].x - k.curves[0].0[0].x)
            .fold(f64::INFINITY, f64::min);
        Ok(Self {
            viewbox,
            keys,
            offset,
            progress,
            widest: a.max(b),
            floor,
            span,
            step,
        })
    }

    pub(super) fn animated(&self) -> bool {
        self.keys.len() > 1 || matches!(self.offset, Curve::Keys(_))
    }

    pub(super) fn fit(&self, size: Vec2, frame: f64, align: f32) -> Result<Rail> {
        let scale = (size / self.viewbox).min_element();
        let center = (size - self.viewbox * scale) * 0.5;
        ensure!(
            self.keys
                .iter()
                .flat_map(|k| &k.curves)
                .flat_map(|c| c.0)
                .all(|p| (p.as_vec2() * scale + center).abs().max_element() <= 65536.),
            "text_path coordinates after fitting exceed +/-65536"
        );
        ensure!(
            self.step * f64::from(scale) >= 0.0625,
            "fitted text_path controls are too close"
        );
        let last = self.keys.len() - 1;
        let t = self.progress.as_ref().map_or(frame, |c| {
            let first = self.keys[0].at;
            first + (self.keys[last].at - first) * f64::from(c.sample(frame)) / 100.
        });
        let i = self.keys.partition_point(|k| k.at < t).min(last);
        let a = &self.keys[i.saturating_sub(1)];
        let b = &self.keys[i];
        let u = if i == 0 {
            0.
        } else {
            ((t - a.at) / (b.at - a.at)).clamp(0., 1.)
        };
        let mut total = 0.;
        let mut pieces = Vec::with_capacity(16 * a.curves.len());
        for (&start, &end) in a.curves.iter().zip(&b.curves) {
            let curve = start.mix(end, u);
            for i in 0..16 {
                let from = f64::from(i) / 16.;
                let to = from + 1. / 16.;
                let length = curve.length(from, to);
                if length > 0. {
                    total += length;
                    pieces.push(Piece {
                        curve,
                        from,
                        end: total,
                    });
                }
            }
        }
        ensure!(total > 0., "degenerate text_path");
        let length = (total * f64::from(scale)) as f32;
        let shortest = if last == 0 {
            length
        } else {
            // Keep the stronger of the horizontal extent and the chord
            // bound, with the format's per-curve and endpoint margins.
            let projected = self.span * f64::from(scale);
            let chords = self.floor * f64::from(scale) - a.curves.len() as f64 / 32.;
            projected.max(chords) as f32 - 0.03125
        };
        let spare = shortest - self.widest;
        let [low, high] = self.offset.bounds();
        ensure!(
            self.widest > 0. && spare * align + low >= 0. && spare * (1. - align) >= high,
            "text_path overflow: line spans {} px, available arc {shortest} px, offset {low}..{high} px",
            self.widest
        );
        Ok(Rail {
            pieces,
            scale,
            center,
            length,
            offset: self.offset.sample(frame),
        })
    }
}

struct Piece {
    curve: Cubic,
    from: f64,
    end: f64,
}

pub(super) struct Rail {
    pieces: Vec<Piece>,
    scale: f32,
    center: Vec2,
    pub length: f32,
    pub offset: f32,
}

impl Rail {
    pub(super) fn pose(&self, x: f32, advance: f32) -> Affine2 {
        let mid = advance * 0.5;
        let distance = f64::from((x + mid) / self.scale);
        let i = self
            .pieces
            .partition_point(|p| p.end < distance)
            .min(self.pieces.len() - 1);
        let start = if i == 0 { 0. } else { self.pieces[i - 1].end };
        let Piece { curve, from, .. } = self.pieces[i];
        let (mut lo, mut hi) = (from, from + 1. / 16.);
        // Invert length locally. Bisection also works at stationary controls.
        for _ in 0..23 {
            let t = (lo + hi) * 0.5;
            if curve.length(from, t) < distance - start {
                lo = t;
            } else {
                hi = t;
            }
        }
        let t = (lo + hi) * 0.5;
        let point = self.center + curve.point(t).as_vec2() * self.scale;
        let dir = curve
            .velocity(t)
            .try_normalize()
            .unwrap_or(DVec2::X)
            .as_vec2();
        Affine2::from_mat2_translation(Mat2::from_cols(dir, dir.perp()), point - dir * mid)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::super::TextPlate;
    use super::*;
    use serde_json::json;
    use std::path::Path;

    fn label(commands: Value) -> Value {
        json!({"text":"ABC","size":18,"text_path":{"type":"path","viewbox":[200,100],
            "stroke":"#ffffff","stroke_width":1,"commands":commands}})
    }

    #[test]
    fn cubic_midpoint_follows_arc_with_a_rigid_tangent_frame() {
        let spec = label(json!([["M", 0, 100], ["C", 0, 0, 200, 0, 200, 100]]));
        let plate = TextPlate::new(spec, Path::new(".")).unwrap();
        assert!(!plate.animated());
        let guide = plate
            .guide
            .as_ref()
            .unwrap()
            .fit(Vec2::new(600., 200.), 0., 0.5)
            .unwrap();
        let pose = guide.pose(guide.length * 0.5 - 5., 10.);
        let position = pose.transform_point2(Vec2::X * 5.);
        assert!(position.distance(Vec2::new(300., 50.)) < 0.001);
        assert!(pose.matrix2.x_axis.distance(Vec2::X) < 0.001);
        assert!(guide.pose(0., 2.).matrix2.x_axis.y < -0.99);
        assert!(guide.pose(guide.length - 2., 2.).matrix2.x_axis.y > 0.99);
    }

    #[test]
    fn reverse_progress_and_offset_move_rendered_clusters_on_fractional_seeks() {
        let mut spec = label(json!([
            {"at":10,"value":[["M",0,30],["L",200,30]]},
            {"at":20,"value":[["M",0,70],["L",200,70]]}
        ]));
        spec["path_progress"] = json!([{"at":0,"value":100},{"at":5,"value":0}]);
        spec["path_offset"] = json!([{"at":0,"value":-20},{"at":5,"value":20}]);
        let plate = TextPlate::new(spec, Path::new(".")).unwrap();
        assert!(plate.animated());
        let image = |frame| plate.render([200, 100], frame).unwrap().data;
        let centroid = |frame| {
            let (mut sum, mut weight) = (Vec2::ZERO, 0.);
            for (i, p) in image(frame).iter().enumerate() {
                sum += Vec2::new((i % 200) as f32, (i / 200) as f32) * p.w;
                weight += p.w;
            }
            sum / weight
        };
        let mid = image(2.5);
        let start = centroid(0.);
        let end = centroid(5.);
        assert!((end - start).distance(Vec2::new(40., -40.)) < 0.1);
        assert!(centroid(2.5).distance((start + end) * 0.5) < 0.1);
        assert_eq!(mid, image(2.5));
    }

    #[test]
    fn detects_mid_morph_overflow_and_offscreen_keys_before_drawing() {
        let base = Path::new(".");
        let mut spec = label(json!([
            {"at":0,"value":[["M",0,0],["L",100,100]]},
            {"at":1,"value":[["M",0,100],["L",100,0]]}
        ]));
        spec["align"] = json!("left");
        let rest = TextPlate::new(spec.clone(), base)
            .unwrap()
            .measure("ABC")
            .unwrap()
            .x;
        spec["path_offset"] = json!(110. - rest);
        assert!(
            TextPlate::new(spec, base)
                .unwrap()
                .render([200, 100], 0.)
                .is_err()
        );
        let mut spec = label(json!([["M", 0, 50], ["L", 200, 50]]));
        spec["path_offset"] = json!([{"at":0,"value":0},{"at":100,"value":200}]);
        assert!(
            TextPlate::new(spec, base)
                .unwrap()
                .render([200, 100], 0.)
                .is_err()
        );
    }
}

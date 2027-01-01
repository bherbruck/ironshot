//! Tracked quads map the unit UV square to canvas pixel edges. Motion is
//! relative to the reference frame, in the tracker's pixel-center convention.
use super::Binding;
use crate::plate::transform::{Curve, Ease};
use anyhow::{Context, Result, ensure};
use ironshot::glam::{DMat3, DVec2, DVec3, Vec2, Vec3};
use serde::Deserialize;
use serde_json::Value;

type Quad = [Vec2; 4];
type Offsets = [[Curve; 2]; 4];

pub(super) struct Plane {
    keys: Vec<Quad>,
    offsets: Option<Box<Offsets>>,
}

/// For both windings, depth is positive over the whole quadrilateral.
pub(crate) struct Map {
    #[cfg(not(target_arch = "wasm32"))]
    forward: DMat3,
    inverse: DMat3,
    bounds: [Vec2; 2],
    edges: [Vec3; 4],
}

fn sides(points: Quad) -> [DVec2; 4] {
    std::array::from_fn(|i| points[(i + 1) % 4].as_dvec2() - points[i].as_dvec2())
}

fn winding(points: Quad) -> Result<f64> {
    let edges = sides(points);
    let mut sign = 0.;
    for i in 0..4 {
        let a = edges[i];
        let b = edges[(i + 1) % 4];
        let z = a.perp_dot(b);
        ensure!(
            z.is_finite()
                && z * z > 1e-24 * a.length_squared() * b.length_squared()
                && sign * z >= 0.,
            "pin needs a strictly convex quad"
        );
        sign = z.signum();
    }
    Ok(sign)
}

impl Map {
    fn new(points: Quad) -> Result<Self> {
        let sign = winding(points)?;
        let [a, b, c, d] = points.map(|p| p.as_dvec2());
        // First solve for the homogeneous weights that put the opposite
        // corner at (1,1). The other three corners fix the two basis vectors.
        let x = b - c;
        let y = d - c;
        let r = a - b + c - d;
        let det = x.perp_dot(y);
        let u = r.perp_dot(y) / det;
        let v = x.perp_dot(r) / det;
        let forward = DMat3::from_cols(
            (b - a + b * u).extend(u),
            (d - a + d * v).extend(v),
            a.extend(1.),
        );
        ensure!(
            1. + u > 0. && 1. + v > 0. && 1. + u + v > 0. && forward.determinant() != 0.,
            "singular pin mapping"
        );
        let inverse = forward.inverse();
        ensure!(inverse.is_finite(), "unbounded pin inverse");
        // Inward unit normals convert the four half-plane tests to signed
        // screen distances. Their product models the pixel footprint at edges.
        let side = sides(points);
        let edges = std::array::from_fn(|i| {
            let n = sign * side[i].perp() / side[i].length();
            n.extend(0.5 - n.dot(points[i].as_dvec2())).as_vec3()
        });
        Ok(Self {
            #[cfg(not(target_arch = "wasm32"))]
            forward,
            inverse,
            edges,
            bounds: [
                points.into_iter().reduce(Vec2::min).unwrap(),
                points.into_iter().reduce(Vec2::max).unwrap(),
            ],
        })
    }

    pub(super) fn bounds(&self) -> [Vec2; 2] {
        self.bounds
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn project(&self, uv: [f64; 2]) -> Option<[f64; 2]> {
        let p = self.forward * DVec2::from_array(uv).extend(1.);
        (p.z > 0. && p.is_finite()).then(|| (p.truncate() / p.z).to_array())
    }

    pub(super) fn resolve(&self, p: Vec2) -> Option<(Vec2, Vec3)> {
        let mut coverage = 1.;
        for edge in self.edges {
            let distance = edge.dot(p.extend(1.));
            if distance <= 0. {
                return None;
            }
            coverage *= distance.min(1.);
        }
        let h = self.inverse * p.as_dvec2().extend(1.);
        if h.z <= 0. || !h.is_finite() {
            return None;
        }
        let uv = (h.truncate() / h.z).as_vec2().clamp(Vec2::ZERO, Vec2::ONE);
        Some((uv, Vec3::new(1., 0., coverage)))
    }
}

fn rect(start: DVec2, size: DVec2) -> Quad {
    [
        start,
        start + DVec2::X * size.x,
        start + size,
        start + DVec2::Y * size.y,
    ]
    .map(|p| p.as_vec2())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Roi {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Surface {
    corners: [[f64; 2]; 4],
    offsets: Option<Box<Offsets>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    offset: [f64; 2],
    #[serde(default)]
    smooth: f64,
}

fn observation(
    row: &Value,
    model: &str,
    center: DVec2,
    size: DVec2,
    reference: bool,
) -> Result<Option<DMat3>> {
    let inliers = row["inliers"].as_u64().context("missing track inliers")?;
    ensure!(
        inliers <= row["matches"].as_u64().context("missing track matches")?,
        "invalid track support"
    );
    let confidence = row["confidence"]
        .as_f64()
        .context("missing track confidence")?;
    if row["status"] == "lost" {
        ensure!(
            confidence == 0.
                && row["motion"].is_null()
                && row["center"].is_null()
                && row["rms_px"].is_null()
                && matches!(
                    row["reason"].as_str(),
                    Some(
                        "no_features"
                            | "too_few_points"
                            | "degenerate"
                            | "weak_consensus"
                            | "outside_frame"
                    )
                ),
            "inconsistent tracking loss"
        );
        return Ok(None);
    }
    ensure!(
        row["status"] == "tracked"
            && row["reason"].is_null()
            && inliers > 0
            && confidence > 0.
            && row["rms_px"].as_f64().is_some_and(|x| x >= 0.),
        "invalid tracked observation"
    );
    let rows = <[[f64; 3]; 3]>::deserialize(&row["motion"])?;
    let [[a, b, _], [c, d, _], [p, q, w]] = rows;
    let m = DMat3::from_cols_array_2d(&rows).transpose();
    let det = m.determinant();
    ensure!(
        w == 1.
            && det.is_finite()
            && det != 0.
            && (model == "homography" || (p == 0. && q == 0.))
            && (model != "similarity" || (a == d && b == -c))
            && (model != "translation" || (a == 1. && b == 0. && c == 0. && d == 1.)),
        "singular or inconsistent {model} motion"
    );
    ensure!(
        !reference || m == DMat3::IDENTITY,
        "reference motion must be identity"
    );
    let h = m * center.extend(1.);
    ensure!(
        h.is_finite() && h.z.abs() >= 1e-12,
        "undefined tracked center"
    );
    let projected = h.truncate() / h.z;
    let recorded = DVec2::new(
        row["center"]["x"].as_f64().context("missing center x")?,
        row["center"]["y"].as_f64().context("missing center y")?,
    );
    ensure!(
        projected.min_element() >= 0.
            && projected.cmplt(size).all()
            && (projected - recorded).abs().max_element() < 1e-5,
        "motion does not match tracked center"
    );
    Ok(Some(m))
}

fn projected(mut points: Quad, m: DMat3) -> Result<Quad> {
    let mut sign = 0.;
    for p in &mut points {
        // KLT starts at pixel center 0; canvas and source UVs start at edge 0.
        let h = m * (p.as_dvec2() - 0.5).extend(1.);
        ensure!(
            h.is_finite() && h.z.abs() >= 1e-12 && sign * h.z >= 0.,
            "pin crosses projective horizon"
        );
        sign = h.z.signum();
        let xy = h.truncate() / h.z;
        ensure!(xy.abs().max_element() <= 1e30, "unbounded pin projection");
        *p = (xy + 0.5).as_vec2();
    }
    winding(points)?;
    Ok(points)
}

impl Patch {
    fn residual(&self, m: DMat3) -> Result<DMat3> {
        // The current image already carries the camera motion. Conjugate the
        // patch translation by it, cancelling the reference shift afterwards.
        let offset = DVec2::from(self.offset);
        let delta = m * offset.extend(0.);
        let weight = m.inverse().row(2);
        let shift = DMat3::from_cols(
            DVec3::X + delta * weight.x,
            DVec3::Y + delta * weight.y,
            DVec3::Z + delta * weight.z,
        );
        let residual = shift * DMat3::from_translation(-offset);
        ensure!(
            residual.is_finite() && residual.z_axis.z.abs() > 1e-12,
            "singular clone offset"
        );
        Ok(residual * (1. / residual.z_axis.z))
    }

    fn apply(
        &self,
        keys: &mut [Quad],
        residuals: &[Option<DMat3>],
        reference: usize,
    ) -> Result<()> {
        let radius = (3. * self.smooth).ceil() as usize;
        let weights: Vec<_> = (0..=2 * radius)
            .map(|i| {
                if i == radius {
                    1.
                } else {
                    (-0.5 * (i.abs_diff(radius) as f64 / self.smooth).powi(2)).exp()
                }
            })
            .collect();
        let total = weights.iter().sum::<f64>();
        // Replicate each end of each contiguous run. No pose on the other
        // side of a tracking loss can affect the smoothed result.
        let mut first = 0;
        while first < keys.len() {
            if residuals[first].is_none() {
                first += 1;
                continue;
            }
            let mut end = first + 1;
            while end < keys.len() && residuals[end].is_some() {
                end += 1;
            }
            for (i, key) in keys.iter_mut().enumerate().take(end).skip(first) {
                if i == reference {
                    continue;
                }
                let mut avg = DMat3::ZERO;
                for (k, &weight) in weights.iter().enumerate() {
                    let j = (i + k).saturating_sub(radius).clamp(first, end - 1);
                    avg += residuals[j].expect("contiguous valid run") * weight;
                }
                *key = projected(*key, avg * (1. / total))?;
            }
            first = end;
        }
        Ok(())
    }
}

impl Plane {
    pub(super) fn new(track: &Value, spec: &Value) -> Result<Self> {
        super::fields(
            track,
            &[
                "version",
                "from",
                "to",
                "reference",
                "width",
                "height",
                "roi",
                "model",
                "frames",
            ],
        )?;
        let model = track["model"].as_str().context("missing pin model")?;
        ensure!(
            track["version"] == 1
                && matches!(
                    model,
                    "translation" | "similarity" | "affine" | "homography"
                ),
            "invalid planar track"
        );
        let size = DVec2::new(
            track["width"].as_f64().context("missing width")?,
            track["height"].as_f64().context("missing height")?,
        );
        let roi = Roi::deserialize(&track["roi"])?;
        let start = DVec2::new(roi.x.into(), roi.y.into());
        let extent = DVec2::new(roi.w.into(), roi.h.into());
        ensure!(
            extent.min_element() > 0. && (start + extent).cmple(size).all(),
            "invalid tracked rectangle"
        );
        let center = start + extent * 0.5;
        let frames = track["frames"].as_array().context("missing track frames")?;
        let origin = track["from"].as_i64().context("missing track origin")?;
        let reference = track
            .get("reference")
            .unwrap_or(&track["from"])
            .as_i64()
            .and_then(|n| n.checked_sub(origin))
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&i| i < frames.len())
            .context("invalid track reference")?;
        let missing_seed =
            track.get("reference").is_some() && frames[reference]["status"] == "lost";
        let patch = spec.get("clone").map(Patch::deserialize).transpose()?;
        ensure!(
            spec["surface"].get("offsets").is_none_or(Value::is_array),
            "surface offsets must contain four coordinate pairs"
        );
        let surface = spec.get("surface").map(Surface::deserialize).transpose()?;
        let (corners, offsets) = if let Some(patch) = &patch {
            let offset = DVec2::from(patch.offset);
            ensure!(
                spec.get("pictures").is_some() && surface.is_none(),
                "clone requires a plate without a surface"
            );
            ensure!(
                offset.abs().cmplt(size).all() && (0.0..=12.).contains(&patch.smooth),
                "invalid clone patch"
            );
            (rect(offset, size), None)
        } else if let Some(surface) = surface {
            ensure!(
                surface.corners.iter().flatten().all(|x| x.abs() <= 65536.),
                "pin corner outside supported range"
            );
            if let Some(offsets) = &surface.offsets {
                for axis in offsets.iter().flatten() {
                    axis.validate(-65536.0..=65536.)?;
                    if let Curve::Keys(keys) = axis {
                        ensure!(
                            keys.len() <= 4096
                                && keys.iter().all(|k| (0..=2_147_483_646).contains(&k.0.at)),
                            "expected up to 4096 offset keys at absolute tracking frames"
                        );
                    }
                }
            }
            (
                surface.corners.map(|p| DVec2::from(p).as_vec2()),
                surface.offsets,
            )
        } else {
            (rect(start, extent), None)
        };
        winding(corners)?;
        let mut keys = vec![corners; frames.len()];
        let mut residuals = Vec::new();
        if patch.is_some() {
            residuals.resize(frames.len(), None);
        }
        let threshold = spec["min_confidence"].as_f64().unwrap_or(0.);
        for (i, row) in frames.iter().enumerate() {
            let Some(m) = observation(row, model, center, size, i == reference)
                .with_context(|| format!("invalid track frame {}", origin + i as i64))?
            else {
                continue;
            };
            ensure!(!missing_seed, "track has motion but its reference is lost");
            if let Some(patch) = &patch {
                if row["confidence"].as_f64().is_some_and(|f| f >= threshold) {
                    residuals[i] = Some(patch.residual(m)?);
                }
            } else {
                keys[i] = projected(corners, m)?;
            }
        }
        if let Some(patch) = patch {
            patch.apply(&mut keys, &residuals, reference)?;
        }
        Ok(Self { keys, offsets })
    }

    fn interval(&self, binding: &Binding, index: usize) -> Result<Interval<'_>> {
        ensure!(binding.usable(index), "unavailable pin observation");
        let from = self.keys[index];
        let moving = binding.usable(index + 1);
        let to = if moving { self.keys[index + 1] } else { from };
        Ok(Interval {
            from,
            to,
            moving,
            clock: binding.first + index as i64,
            offsets: self.offsets.as_deref(),
        })
    }

    pub(super) fn map(&self, binding: &Binding, index: usize, phase: f64) -> Result<Map> {
        ensure!((0.0..=1.).contains(&phase), "invalid pin phase");
        let interval = self.interval(binding, index)?;
        let (quad, _) = interval.corrected(phase)?;
        Map::new(quad)
    }

    pub(super) fn check_interval(
        &self,
        binding: &Binding,
        index: usize,
        lo: f64,
        hi: f64,
    ) -> Result<()> {
        ensure!(lo >= 0. && lo <= hi && hi <= 1., "invalid pin interval");
        let interval = self.interval(binding, index)?;
        ensure!(
            !folds(interval.raw(lo), interval.raw(hi), 0.),
            "tracked pin folds between frames"
        );
        if self.offsets.is_some() {
            interval.check(lo, hi, 8)?;
        }
        Ok(())
    }
}

struct Interval<'a> {
    from: Quad,
    to: Quad,
    moving: bool,
    clock: i64,
    offsets: Option<&'a Offsets>,
}

/// Signed corner turns are quadratic over a linear motion segment. Check
/// their interior minima as well as their endpoints, including mirrored pins.
fn folds(start: Quad, end: Quad, radius: f64) -> bool {
    let x = sides(start);
    let y = sides(end);
    let sign = x[0].perp_dot(x[1]).signum();
    let span = |i: usize| x[i].abs().element_sum().max(y[i].abs().element_sum());
    (0..4).any(|i| {
        let j = (i + 1) % 4;
        // Each edge component may drift by twice the per-axis departure.
        let margin = 2. * radius * (span(i) + span(j) + 4. * radius);
        let a = sign * x[i].perp_dot(x[j]) - margin;
        let c = sign * y[i].perp_dot(y[j]) - margin;
        let b = sign * (x[i].perp_dot(y[j]) + y[i].perp_dot(x[j])) - 2. * margin;
        a <= 0. || c <= 0. || (b < 0. && b * b >= 4. * a * c)
    })
}

impl Interval<'_> {
    fn raw(&self, phase: f64) -> Quad {
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * phase as f32)
    }

    fn corrected(&self, phase: f64) -> Result<(Quad, [[f32; 2]; 4])> {
        let mut points = self.raw(phase);
        let mut eased = [[0.; 2]; 4];
        let Some(offsets) = self.offsets else {
            return Ok((points, eased));
        };
        let sign = winding(points)?;
        let time = self.clock as f64 + if self.moving { phase } else { 0. };
        for (i, axes) in offsets.iter().enumerate() {
            for (j, curve) in axes.iter().enumerate() {
                // A hold extends to the left limit at phase 1. Looking up
                // the integer clock avoids rounding a late tap to the next key.
                let outgoing = match curve {
                    Curve::Constant(_) => Ease::Linear,
                    Curve::Keys(keys) => {
                        let n = keys.partition_point(|k| k.0.at <= self.clock);
                        if n == 0 {
                            Ease::Linear
                        } else {
                            keys[n - 1].0.ease
                        }
                    }
                };
                let offset = curve.sample(if outgoing == Ease::Hold {
                    self.clock as f64
                } else {
                    time
                });
                points[i][j] += offset;
                if matches!(outgoing, Ease::Smooth | Ease::Bezier) {
                    eased[i][j] = offset;
                }
            }
        }
        ensure!(winding(points)? == sign, "corrected pin flips orientation");
        Ok((points, eased))
    }

    fn check(&self, lo: f64, hi: f64, depth: u8) -> Result<()> {
        let (a, left) = self.corrected(lo)?;
        let (b, right) = self.corrected(hi)?;
        // Eased axes stay within their endpoint range. Subdivide only when
        // that conservative bound cannot establish a strictly positive turn.
        let radius = left
            .into_iter()
            .flatten()
            .zip(right.into_iter().flatten())
            .map(|(x, y)| (f64::from(x) - f64::from(y)).abs())
            .fold(0., f64::max);
        if folds(a, b, radius) {
            ensure!(
                radius > 0. && depth > 0,
                "corrected pin may fold at tracking frame {}",
                self.clock
            );
            let mid = (lo + hi) * 0.5;
            self.check(lo, mid, depth - 1)?;
            self.check(mid, hi, depth - 1)?;
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use ironshot::glam::vec2;
    use serde_json::json;

    #[test]
    fn perspective_and_mirror_agree_on_sample_and_render() -> Result<()> {
        let [a, b, c, d] = [
            vec2(16., 16.),
            vec2(112., 16.),
            vec2(96., 80.),
            vec2(32., 80.),
        ];
        for quad in [[a, b, c, d], [b, a, d, c]] {
            let map = Map::new(quad)?;
            assert_eq!(map.bounds(), [a, vec2(112., 80.)]);
            // A trapezoid's diagonal intersection is not its centroid.
            let center = map.project([0.5; 2]).unwrap();
            assert!((center[0] - 64.).abs() < 1e-9 && (center[1] - 54.4).abs() < 1e-9);
            for uv in [[0., 0.], [1., 1.], [0.125, 0.75], [0.5, 0.5]] {
                let p = DVec2::from(map.project(uv).unwrap()).as_vec2();
                let (sample, _) = map.resolve(p).context("lost point")?;
                assert!(sample.abs_diff_eq(DVec2::from(uv).as_vec2(), 1e-6));
            }
        }
        assert!(Map::new([a, c, b, d]).is_err());
        assert!(Map::new([a, b, b, d]).is_err());
        Ok(())
    }

    #[test]
    fn pixel_centers_and_edge_coverage() -> Result<()> {
        let quad = rect(DVec2::ZERO, DVec2::splat(8.));
        let map = Map::new(quad)?;
        let (uv, shade) = map.resolve(Vec2::splat(0.5)).unwrap();
        assert_eq!(uv, Vec2::splat(1. / 16.));
        assert_eq!(shade, Vec3::new(1., 0., 1.));
        assert_eq!(map.resolve(Vec2::ZERO).unwrap().1.z, 0.25);
        assert_eq!(map.resolve(vec2(-0.25, 3.)).unwrap().1.z, 0.25);
        assert!(map.resolve(vec2(-0.5, 3.)).is_none());
        let doubled = projected(quad, DMat3::from_scale(DVec2::splat(2.)))?;
        assert_eq!(doubled[0], Vec2::splat(-0.5));
        assert_eq!(doubled[2], Vec2::splat(15.5));
        let horizon = DMat3::from_cols(DVec3::new(1., 0., -0.25), DVec3::Y, DVec3::Z);
        assert!(projected(quad, horizon).is_err());
        Ok(())
    }

    fn track() -> Value {
        json!({"version":1,"width":64,"height":48,"from":9,"to":11,"reference":10,
        "roi":{"x":8,"y":8,"w":16,"h":16},"model":"similarity",
        "frames":[
            {"frame":9,"status":"tracked","motion":[[2,0,0],[0,2,0],[0,0,1]],
                "center":{"x":32,"y":32},"matches":8,"inliers":8,"confidence":1,"rms_px":0},
            {"frame":10,"status":"tracked","motion":[[1,0,0],[0,1,0],[0,0,1]],
                "center":{"x":16,"y":16},"matches":8,"inliers":8,"confidence":1,"rms_px":0}
        ]})
    }

    #[test]
    fn reject_inconsistent_motion_and_bad_reference() -> Result<()> {
        let mut data = track();
        let plain = json!({});
        let p = Plane::new(&data, &plain)?;
        assert_eq!(p.keys[0][0], Vec2::splat(15.5));
        assert_eq!(p.keys[1][0], Vec2::splat(8.));
        data["reference"] = json!(9);
        assert!(Plane::new(&data, &plain).is_err());
        data["reference"] = json!(10);
        data["model"] = json!("translation");
        assert!(Plane::new(&data, &plain).is_err());
        data["model"] = json!("homography");
        data["frames"][0]["center"]["x"] = json!(31);
        assert!(Plane::new(&data, &plain).is_err());
        Ok(())
    }

    #[test]
    fn clone_uses_relative_displacement_and_holds_reference_across_smoothing() -> Result<()> {
        let mut spec = json!({"pictures":[9,10],"clone":{"offset":[5,3]}});
        let plain = Plane::new(&track(), &spec)?;
        assert_eq!(plain.keys[0][0], vec2(10., 6.));
        assert_eq!(plain.keys[1][0], vec2(5., 3.));
        spec["clone"]["smooth"] = json!(1);
        let smooth = Plane::new(&track(), &spec)?;
        assert!((5.0..10.).contains(&smooth.keys[0][0].x));
        assert_eq!(smooth.keys[1], plain.keys[1]);
        spec["surface"] = json!({"corners":[[0,0],[1,0],[1,1],[0,1]]});
        assert!(Plane::new(&track(), &spec).is_err());
        Ok(())
    }

    #[test]
    fn offset_clock_is_absolute_and_a_hold_does_not_ramp_before_a_cut() -> Result<()> {
        let spec = json!({"surface":{"corners":[[0,0],[24,0],[24,24],[0,24]],
            "offsets":[[[{"at":9,"value":1,"ease":"hold"},{"at":10,"value":20}],
                        [{"at":9,"value":0,"ease":"smooth"},{"at":10,"value":2}]],
                       [0,0],[0,0],[0,0]]}});
        let plane = Plane::new(&track(), &spec)?;
        let interval = Interval {
            clock: 9,
            moving: true,
            from: plane.keys[0],
            to: plane.keys[1],
            offsets: plane.offsets.as_deref(),
        };
        interval.check(0., 1., 8)?;
        assert_eq!(interval.corrected(0.5)?.0[0], vec2(0.75, 0.75));
        assert_eq!(interval.corrected(1.)?.0[0], vec2(1., 2.));
        let mut turned = interval.from;
        turned.rotate_left(2);
        assert!(folds(interval.from, turned, 0.));
        Ok(())
    }
}

//! Tracking on the output clip's clock. Renderers and sample queries resolve
//! losses against the same observations, independent of seek order.
mod plane;
mod surface;
pub(crate) use surface::Print;

use anyhow::{Context, Result, bail, ensure};
use ironshot::glam::{Vec2, Vec3};
use serde_json::Value;

pub(crate) enum Warp {
    Plane(plane::Map),
    Surface(surface::Map),
}

impl Warp {
    pub(crate) fn resolve(&self, p: Vec2) -> Option<(Vec2, Vec3)> {
        match self {
            Self::Plane(m) => m.resolve(p),
            Self::Surface(m) => m.resolve(p),
        }
    }

    pub(crate) fn bounds(&self) -> [Vec2; 2] {
        match self {
            Self::Plane(m) => {
                // Edge antialiasing reaches half a pixel outside the quad.
                let [lo, hi] = m.bounds();
                [lo - Vec2::splat(0.5), hi + Vec2::splat(0.5)]
            }
            Self::Surface(m) => m.bounds(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct PinSample {
    pub point: Option<[f64; 2]>,
    pub clock: String,
    pub confidence: Value,
    pub status: String,
}

enum Time {
    Pictures { ordinals: Vec<u32>, blur: f64 },
    Rate { start: i128, step: i128, den: i128 },
}

fn rate(value: &Value) -> Result<[i128; 2]> {
    let [n, d]: [u32; 2] =
        serde_json::from_value(value.clone()).context("expected a pin rate pair")?;
    ensure!(
        (1..=1_000_000).contains(&d) && (d..=240 * d).contains(&n),
        "expected 1..240 fps with denominator 1..1000000"
    );
    Ok([i128::from(n), i128::from(d)])
}

impl Time {
    fn new(spec: &Value, length: u32) -> Result<Self> {
        let [n, d] = rate(&spec["project_rate"])?;
        if let Some(pictures) = spec.get("pictures") {
            ensure!(
                spec.get("rate").is_none() && spec.get("in").is_none(),
                "choose a pin rate or pictures"
            );
            let pictures = pictures.as_array().context("expected pin.pictures array")?;
            ensure!(
                pictures.len() == length as usize && length <= 100_000,
                "pin requires one picture per frame, at most 100000"
            );
            let ordinals = pictures
                .iter()
                .map(|v| {
                    v.as_u64()
                        .filter(|&n| n < 2_147_483_647)
                        .map(|n| n as u32)
                        .context("invalid pin picture")
                })
                .collect::<Result<Vec<_>>>()?;
            return Ok(Self::Pictures {
                ordinals,
                blur: unit(spec, "picture_blur", 0.)?,
            });
        }
        ensure!(
            spec.get("picture_blur").is_none(),
            "pin.picture_blur requires pictures"
        );
        let [num, den] = rate(&spec["rate"])?;
        let (offset, divisor): (i64, u32) = spec
            .get("in")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()?
            .unwrap_or((0, 1));
        ensure!(
            offset.unsigned_abs() <= 9_007_199_254_740_991 && (1..=1_000_000).contains(&divisor),
            "invalid pin offset"
        );
        let scale = den * n;
        Ok(Self::Rate {
            start: i128::from(offset) * scale,
            step: num * d * i128::from(divisor),
            den: scale * i128::from(divisor),
        })
    }

    fn exact(&self, local: u32) -> (i128, i128) {
        match self {
            Self::Pictures { ordinals, .. } => (i128::from(ordinals[local as usize]), 1),
            Self::Rate { start, step, den } => (start + i128::from(local) * step, *den),
        }
    }

    // Keep signed frame numbers separate from subframes. In particular, the
    // largest valid in-point can no longer represent half frames in f64.
    fn position(&self, local: u32) -> (i64, f64) {
        let (n, d) = self.exact(local);
        (n.div_euclid(d) as i64, n.rem_euclid(d) as f64 / d as f64)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn label(&self, local: u32) -> String {
        let (num, den) = self.exact(local);
        let (mut a, mut b) = (num.abs(), den);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let (n, d) = (num / a, den / a);
        if d == 1 {
            n.to_string()
        } else {
            format!("{n}/{d}")
        }
    }
}

fn fields(value: &Value, allowed: &[&str]) -> Result<()> {
    for (name, v) in value.as_object().context("expected a pin object")? {
        ensure!(allowed.contains(&name.as_str()), "unknown pin field {name}");
        ensure!(!v.is_null(), "pin field {name} cannot be null");
    }
    Ok(())
}

fn unit(spec: &Value, key: &str, default: f64) -> Result<f64> {
    match spec.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|x| (0.0..=1.).contains(x))
            .with_context(|| format!("pin.{key} must be in 0..1")),
    }
}

fn cloth_options(spec: &Value, baked: bool) -> Result<f64> {
    if let Some(material) = spec.get("material") {
        ensure!(baked, "pin.material requires baked cloth");
        fields(material, &["finish", "strength", "light", "scale"])?;
        ensure!(
            matches!(
                material["finish"].as_str(),
                Some("ink" | "embroidery" | "vinyl" | "foil")
            ),
            "invalid pin material finish"
        );
        unit(material, "strength", 1.)?;
        for (name, range) in [("light", -180.0..=180.), ("scale", 0.5..=3.)] {
            if let Some(v) = material.get(name) {
                ensure!(
                    v.as_f64().is_some_and(|x| range.contains(&x)),
                    "invalid pin material {name}"
                );
            }
        }
    }
    let Some(cloth) = spec.get("cloth") else {
        return Ok(1.);
    };
    ensure!(baked, "pin.cloth requires baked cloth");
    fields(
        cloth,
        &["deformation", "shading", "sheen", "occlusion", "relief"],
    )?;
    for key in ["shading", "sheen", "occlusion", "relief"] {
        unit(cloth, key, 0.)?;
    }
    unit(cloth, "deformation", 1.)
}

// The geometry module checks topology and deformation. Validate the observation
// records here, before using their status and support for loss decisions.
fn mesh_observations(track: &Value, first: i64, frames: &[Value]) -> Result<()> {
    fields(
        track,
        &[
            "version",
            "from",
            "to",
            "model",
            "width",
            "height",
            "reference_frame",
            "grid",
            "frames",
            "depths",
            "cloth",
        ],
    )?;
    fields(
        &track["grid"],
        &[
            "cols",
            "rows",
            "coordinates",
            "order",
            "diagonal",
            "reference",
        ],
    )?;
    let reference = track["reference_frame"]
        .as_i64()
        .filter(|n| (first..first + frames.len() as i64).contains(n))
        .context("invalid surface reference frame")?;
    let depth = track.get("depths").is_some();
    for (i, row) in frames.iter().enumerate() {
        let frame = first + i as i64;
        let keys = [
            "confidence",
            "frame",
            "inliers",
            "matches",
            "min_area_ratio",
            "reason",
            "status",
            "support",
            "vertices",
        ];
        ensure!(
            row.as_object()
                .is_some_and(|r| r.len() == keys.len() && keys.iter().all(|k| r.contains_key(*k)))
                && row["confidence"].is_array(),
            "invalid fields on surface frame {frame}"
        );
        let matches = row["matches"]
            .as_u64()
            .filter(|&n| n <= 384)
            .context("invalid surface matches")?;
        ensure!(
            row["inliers"].as_u64().is_some_and(|n| n <= matches),
            "invalid surface inliers at frame {frame}"
        );
        let ratio = &row["min_area_ratio"];
        if frame != reference && row["status"] == "lost" {
            ensure!(
                ratio.is_null()
                    && matches!(
                        row["reason"].as_str(),
                        Some(
                            "weak_support"
                                | "planar_degenerate"
                                | "planar_fold"
                                | "texture"
                                | "singular"
                                | "fold"
                        )
                    ),
                "invalid surface loss at frame {frame}"
            );
        } else {
            let status = if frame == reference {
                "reference"
            } else {
                "tracked"
            };
            ensure!(
                row["status"] == status && row["reason"].is_null(),
                "invalid surface status at frame {frame}"
            );
            let valid = if depth {
                ratio.is_null()
            } else {
                ratio.as_f64().is_some_and(|x| x >= 0.14)
            };
            ensure!(valid, "invalid projected area at frame {frame}");
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Loss {
    Hold,
    Hide,
    Error,
}

pub(crate) struct Binding {
    time: Time,
    length: u32,
    track: Value,
    first: i64,
    prior: Vec<Option<usize>>,
    loss: Loss,
    plane: Option<plane::Plane>,
    deformation: f64,
}

impl Binding {
    pub(crate) fn new(spec: &Value, length: u32, canvas: [u32; 2]) -> Result<Self> {
        fields(
            spec,
            &[
                "track",
                "project_rate",
                "rate",
                "in",
                "pictures",
                "picture_blur",
                "min_confidence",
                "loss",
                "surface",
                "clone",
                "after_effects",
                "material",
                "cloth",
            ],
        )?;
        ensure!(
            length > 0 && !canvas.contains(&0),
            "invalid pin duration or canvas"
        );
        if let Some(after) = spec.get("after_effects") {
            ensure!(
                after.is_u64(),
                "pin.after_effects must be a nonnegative integer"
            );
        }
        let time = Time::new(spec, length)?;
        let track = &spec["track"];
        let first = track["from"].as_i64().context("missing tracking range")?;
        let frames = track["frames"].as_array().context("missing track frames")?;
        let mesh = track["model"] == "surface";
        let counts = if mesh { 2..=10000 } else { 1..=100000 };
        ensure!(
            track["version"] == 1
                && (0..=2_147_483_646).contains(&first)
                && counts.contains(&frames.len())
                && first + frames.len() as i64 <= 2_147_483_647
                && track["to"] == first + frames.len() as i64,
            "invalid tracking range or version"
        );
        let dimension = |name: &str| {
            track[name]
                .as_u64()
                .filter(|n| (1..=8192).contains(n))
                .map(|n| n as u32)
                .context("invalid track dimensions")
        };
        let size = [dimension("width")?, dimension("height")?];
        let threshold = unit(spec, "min_confidence", 0.)?;
        let loss = match spec.get("loss").map(Value::as_str) {
            None | Some(Some("hold")) => Loss::Hold,
            Some(Some("hide")) => Loss::Hide,
            Some(Some("error")) => Loss::Error,
            _ => bail!("expected hold, hide or error"),
        };
        let deformation = cloth_options(spec, mesh && track["cloth"].is_object())?;
        if let Some(surface) = spec.get("surface") {
            fields(surface, &["corners", "offsets"])?;
        }
        if let Some(patch) = spec.get("clone") {
            fields(patch, &["offset", "smooth"])?;
            ensure!(
                !mesh
                    && size == canvas
                    && spec.get("surface").is_none()
                    && spec.get("pictures").is_some(),
                "pin.clone requires a canvas-sized planar picture track"
            );
            if let Some(smooth) = patch.get("smooth") {
                ensure!(
                    smooth.as_f64().is_some_and(|n| (0.0..=12.).contains(&n)),
                    "invalid pin.clone.smooth"
                );
            }
        }
        let plane = if mesh {
            ensure!(
                size == canvas && size.iter().all(|&n| n >= 129) && spec.get("surface").is_none(),
                "surface track must match the canvas and supply its own surface"
            );
            mesh_observations(track, first, frames)?;
            surface::validate(track)?;
            None
        } else {
            Some(plane::Plane::new(track, spec)?)
        };
        let mut prior = Vec::with_capacity(frames.len());
        let mut last = None;
        for (i, row) in frames.iter().enumerate() {
            let frame = first + i as i64;
            ensure!(row["frame"] == frame, "non-consecutive track frames");
            let confidence = row[if mesh { "support" } else { "confidence" }]
                .as_f64()
                .filter(|v| (0.0..=1.).contains(v))
                .context("invalid tracking confidence")?;
            if row["status"] != "lost" && confidence >= threshold {
                last = Some(i);
            }
            prior.push(last);
        }
        let binding = Self {
            time,
            length,
            track: track.clone(),
            first,
            prior,
            loss,
            plane,
            deformation,
        };
        if loss == Loss::Error || spec.get("surface").is_some() || spec.get("clone").is_some() {
            binding.preflight()?;
        }
        Ok(binding)
    }

    fn usable(&self, index: usize) -> bool {
        self.prior.get(index) == Some(&Some(index))
    }

    fn index(&self, frame: i64) -> Option<usize> {
        usize::try_from(frame - self.first)
            .ok()
            .filter(|i| *i < self.prior.len())
    }

    fn observation(&self, index: usize, phase: f64) -> Option<(usize, f64)> {
        if self.usable(index) {
            Some((index, if self.usable(index + 1) { phase } else { 0. }))
        } else if self.loss == Loss::Hold {
            self.prior[index].map(|held| (held, 0.))
        } else {
            None
        }
    }

    fn check(&self, frame: i64, lo: f64, hi: f64) -> Result<()> {
        let Some(i) = self.index(frame) else {
            ensure!(
                self.loss != Loss::Error,
                "pin needs missing track frame {frame}"
            );
            return Ok(());
        };
        let Some((chosen, start)) = self.observation(i, lo) else {
            ensure!(
                self.loss != Loss::Error,
                "lost or weak tracking at frame {frame}"
            );
            return Ok(());
        };
        if let Some(plane) = &self.plane {
            let end = if chosen == i && self.usable(i + 1) {
                hi
            } else {
                0.
            };
            plane.check_interval(self, chosen, start, end)?;
        }
        Ok(())
    }

    fn preflight(&self) -> Result<()> {
        match &self.time {
            Time::Pictures { ordinals, blur } => {
                let radius = *blur * 0.5;
                for &picture in ordinals {
                    let frame = i64::from(picture);
                    self.check(frame, 0., radius)?;
                    if radius > 0.
                        && self
                            .index(frame)
                            .is_some_and(|i| i > 0 && self.usable(i) && self.usable(i - 1))
                    {
                        self.check(frame - 1, 1. - radius, 1.)?;
                    }
                }
            }
            Time::Rate { .. } => {
                let (start, left) = self.time.position(0);
                let (last, right) = self.time.position(self.length);
                let stop = last + i64::from(right > 0.);
                let end = self.first + self.prior.len() as i64;
                ensure!(
                    self.loss != Loss::Error || (start >= self.first && stop <= end),
                    "pin needs track frames [{start}, {stop}), available [{}, {end})",
                    self.first
                );
                for frame in start.max(self.first)..stop.min(end) {
                    let lo = if frame == start { left } else { 0. };
                    let hi = if frame == last { right } else { 1. };
                    self.check(frame, lo, hi)?;
                }
            }
        }
        Ok(())
    }

    fn map(&self, index: usize, phase: f64) -> Result<Warp> {
        match &self.plane {
            Some(plane) => plane.map(self, index, phase).map(Warp::Plane),
            None => {
                surface::Map::new(&self.track, index, phase, self.deformation).map(Warp::Surface)
            }
        }
    }

    /// Shutter taps belong to their centre frame. A cut between unrelated
    /// source pictures must not create a false motion path across that cut.
    pub(crate) fn warp(&self, local_frame: f64) -> Result<Option<Warp>> {
        let whole = local_frame.round();
        if !(0.0..f64::from(self.length)).contains(&whole) {
            return Ok(None);
        }
        let tap = local_frame - whole;
        let (frame, fraction) = self.time.position(whole as u32);
        let Some(center) = self.index(frame) else {
            return Ok(None);
        };
        let (index, phase) = match &self.time {
            Time::Pictures { blur, .. } => {
                let shift = tap * blur;
                if shift < 0. && center > 0 && self.usable(center) && self.usable(center - 1) {
                    (center - 1, 1. + shift)
                } else {
                    (center, shift.max(0.))
                }
            }
            Time::Rate { step, den, .. } => {
                let phase = fraction + tap * (*step as f64) / (*den as f64);
                let carry = phase.floor();
                let shifted = center as i64 + carry as i64;
                if shifted < 0 {
                    (0, 0.)
                } else if shifted >= self.prior.len() as i64 {
                    (self.prior.len() - 1, 0.)
                } else {
                    (shifted as usize, phase - carry)
                }
            }
        };
        self.observation(index, phase)
            .map(|(i, t)| self.map(i, t))
            .transpose()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn sample(&self, delta: u32, uv: [f64; 2]) -> Result<PinSample> {
        ensure!(delta < self.length, "frame outside pin");
        ensure!(
            uv.into_iter().all(|f| (0.0..=1.).contains(&f)),
            "invalid UV coordinates"
        );
        let (frame, phase) = self.time.position(delta);
        let mut out = PinSample {
            point: None,
            clock: self.time.label(delta),
            status: "outside_track".to_owned(),
            confidence: if self.plane.is_some() {
                Value::Null
            } else {
                Value::from(0)
            },
        };
        let Some(current) = self.index(frame) else {
            return Ok(out);
        };
        let row = &self.track["frames"][current];
        let score = if self.plane.is_some() {
            "confidence"
        } else {
            "support"
        };
        out.confidence = row[score].clone();
        let Some((index, t)) = self.observation(current, phase) else {
            out.status = row["reason"]
                .as_str()
                .unwrap_or("low_confidence")
                .to_owned();
            return Ok(out);
        };
        // A held position still reports the requested observation's score.
        if t != 0. {
            let a = row[score].as_f64().context("missing tracking score")?;
            let b = self.track["frames"][index + 1][score]
                .as_f64()
                .context("missing tracking score")?;
            out.confidence = Value::from(a + (b - a) * t);
        }
        out.point = match self.map(index, t)? {
            Warp::Plane(m) => m.project(uv),
            Warp::Surface(m) => m.project(uv),
        };
        out.status = match out.point {
            None => "occluded",
            Some(_) if index != current => "held",
            Some(_) => "ok",
        }
        .to_owned();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn track() -> Value {
        let frames = (0..4)
            .map(|i| {
                let dx = i * 8;
                json!({"frame":10+i, "status":"tracked","matches":8,"inliers":8,
                "confidence":if i==2 {0.5}else{1.0}, "rms_px":0,
                "motion":[[1,0,dx],[0,1,0],[0,0,1]],"center":{"x":16+dx,"y":16}})
            })
            .collect::<Vec<_>>();
        json!({"version":1,"from":10,"to":14,"width":64,"height":64,
            "model":"translation","roi":{"x":8,"y":8,"w":16,"h":16},"frames":frames})
    }

    fn at(pin: &Binding, time: f64, x: f32) -> Result<()> {
        let warp = pin.warp(time)?.context("expected a visible pin")?;
        let (uv, light) = warp.resolve(Vec2::new(x, 16.)).context("missing center")?;
        assert_eq!(uv, Vec2::splat(0.5));
        assert_eq!(light, Vec3::new(1., 0., 1.));
        Ok(())
    }

    #[test]
    fn picture_taps_follow_source_neighbors_and_respect_center_loss() -> Result<()> {
        let mut spec = json!({"track":track(),"project_rate":[24,1],"pictures":[11,13,12],
            "picture_blur":1,"min_confidence":0.75,"loss":"hide"});
        let pin = Binding::new(&spec, 3, [64, 64])?;
        at(&pin, -0.25, 22.)?;
        at(&pin, 0.25, 24.)?;
        at(&pin, 0.75, 40.)?;
        assert!(pin.warp(1.75)?.is_none());
        spec["loss"] = json!("hold");
        let pin = Binding::new(&spec, 3, [64, 64])?;
        at(&pin, 1.75, 24.)?;
        at(&pin, 2.25, 24.)?;
        spec["loss"] = json!("error");
        assert!(Binding::new(&spec, 3, [64, 64]).is_err());
        spec["pictures"] = json!([11, 13]);
        let pin = Binding::new(&spec, 2, [64, 64])?;
        at(&pin, 1.25, 40.)
    }

    #[test]
    fn strict_rate_checks_the_whole_half_open_interval() -> Result<()> {
        let mut spec = json!({"track":track(),"project_rate":[60000,1001],"rate":[30000,1001],
            "in":[21,2],"loss":"error","min_confidence":0.75});
        let pin = Binding::new(&spec, 3, [64, 64])?;
        at(&pin, 0., 20.)?;
        at(&pin, 0.25, 21.)?;
        assert!(Binding::new(&spec, 4, [64, 64]).is_err());
        spec["in"] = json!([13, 1]);
        assert!(Binding::new(&spec, 2, [64, 64]).is_ok());
        assert!(Binding::new(&spec, 3, [64, 64]).is_err());
        Ok(())
    }

    #[test]
    fn signed_positions_skip_centers_outside_and_clamp_only_endpoint_taps() -> Result<()> {
        let pin = Binding::new(
            &json!({"track":track(),"project_rate":[24,1],"rate":[60,1],
            "in":[-1,2]}),
            7,
            [64, 64],
        )?;
        assert!(pin.warp(4.25)?.is_none());
        at(&pin, 4.75, 27.)?;
        assert!(pin.warp(5.75)?.is_none());
        let pin = Binding::new(
            &json!({"track":track(),"project_rate":[24,1],"rate":[24,1],
            "in":[10,1]}),
            4,
            [64, 64],
        )?;
        at(&pin, -0.25, 16.)?;
        at(&pin, 3.25, 40.)
    }

    #[test]
    fn invalid_normalized_fields_fail_before_rendering() {
        let spec = json!({"track":track(),"project_rate":[24,1],"rate":[24,1]});
        for (key, value) in [
            ("in", json!([0, 0])),
            ("rate", json!([241, 1])),
            ("project_rate", json!([1, 2])),
            ("loss", json!(false)),
            ("picture_blur", json!(0)),
            ("pictures", json!([1])),
            ("min_confidence", Value::Null),
            ("after_effects", json!(1.5)),
            ("extra", json!(true)),
        ] {
            let mut bad = spec.clone();
            bad[key] = value;
            assert!(Binding::new(&bad, 1, [64, 64]).is_err(), "{key}");
        }
    }
}

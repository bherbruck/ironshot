//! Local track observations. Keep the requested observation's confidence
//! even when the loss policy holds a preceding usable position.
mod plane;
mod surface;
use super::*;
use ironshot::glam::DVec2;

enum Time {
    Pictures(Vec<u32>),
    Rate { start: i128, step: i128, den: i128 },
}

impl Time {
    fn new(spec: &Value, doc: &Value, base: &Path, source: &Source) -> Result<Self> {
        if let Some(plate) = spec.get("plate") {
            ensure!(
                spec.get("rate").is_none() && spec.get("in").is_none(),
                "choose plate or rate"
            );
            ensure!(
                source.length <= 100_000,
                "plate-bound pin exceeds 100000 frames"
            );
            let clips = doc["clips"].as_array().context("missing clips")?;
            let mut selected: Vec<_> = clips
                .iter()
                .filter(|c| {
                    if plate.is_string() {
                        &c["id"] == plate
                    } else {
                        plate["src"].is_string()
                            && c["src"] == plate["src"]
                            && c["track"] == plate["track"]
                    }
                })
                .collect();
            selected.sort_by_key(|c| c["at"].as_i64());
            let end = source.at + i64::from(source.length);
            let mut ordinals = Vec::with_capacity(source.length as usize);
            for part in selected {
                let at = part["at"].as_i64().context("invalid plate start")?;
                let stop = at
                    .checked_add(part["duration"].as_i64().context("invalid plate length")?)
                    .context("plate span overflow")?;
                let lo = at.max(source.at);
                let hi = end.min(stop);
                if lo >= hi {
                    continue;
                }
                ensure!(
                    lo == source.at + ordinals.len() as i64,
                    "expected exactly one plate at frame {lo}"
                );
                let plate = Source::media(doc, base, part)?;
                ensure!(
                    matches!(plate.timeline, Timeline::Movie(_)),
                    "expected a movie plate"
                );
                for frame in lo..hi {
                    let number = plate.picture(frame)?.0;
                    if spec.get("clone").is_some() {
                        ensure!(
                            source.picture(frame)?.0 == number,
                            "clone must show the same movie pictures"
                        );
                    }
                    ordinals.push(number);
                }
            }
            ensure!(
                ordinals.len() == source.length as usize,
                "plate does not cover the clip"
            );
            return Ok(Self::Pictures(ordinals));
        }
        let fps = rate(&spec["rate"])?;
        let (offset, divisor) = spec.get("in").map(fraction).transpose()?.unwrap_or((0, 1));
        ensure!(
            offset.unsigned_abs() <= 9_007_199_254_740_991 && divisor <= 1_000_000,
            "invalid pin offset"
        );
        let [n, d] = source.mapping.rate;
        let base = i128::from(fps.denominator()) * i128::from(n);
        Ok(Self::Rate {
            start: i128::from(offset) * base,
            step: i128::from(fps.numerator()) * i128::from(d) * i128::from(divisor),
            den: base * i128::from(divisor),
        })
    }

    fn at(&self, delta: u32) -> (f64, String) {
        match self {
            Self::Pictures(pics) => {
                let n = pics[delta as usize];
                (f64::from(n), n.to_string())
            }
            Self::Rate { start, step, den } => {
                let num = start + i128::from(delta) * step;
                let (mut a, mut b) = (num.abs(), *den);
                while b != 0 {
                    (a, b) = (b, a % b);
                }
                let (n, d) = (num / a, den / a);
                (
                    n as f64 / d as f64,
                    if d == 1 {
                        n.to_string()
                    } else {
                        format!("{n}/{d}")
                    },
                )
            }
        }
    }
}

pub(super) struct Binding {
    time: Time,
    track: Value,
    first: i64,
    prior: Vec<Option<usize>>,
    hold: bool,
    plane: Option<plane::Plane>,
    deformation: f64,
}

impl Binding {
    pub fn new(spec: &Value, doc: &Value, base: &Path, source: &Source) -> Result<Self> {
        let path = local(
            base,
            spec["path"].as_str().context("pin needs a track file")?,
        )?;
        let track = read_json(&path, 64 << 20)?;
        let first = track["from"].as_i64().context("missing tracking range")?;
        let frames = track["frames"].as_array().context("missing track frames")?;
        ensure!(
            (0..=2_147_483_646).contains(&first)
                && (1..=100_000).contains(&frames.len())
                && track["to"] == first + frames.len() as i64,
            "invalid tracking range"
        );
        let threshold = spec["min_confidence"].as_f64().unwrap_or(0.);
        ensure!((0.0..=1.).contains(&threshold), "invalid pin confidence");
        let hold = match spec["loss"].as_str().unwrap_or("hold") {
            "hold" => true,
            "hide" | "error" => false,
            _ => bail!("expected hold, hide or error"),
        };
        let mesh = track["model"] == "surface";
        let plane = if mesh {
            ensure!(
                track["width"] == doc["size"][0] && track["height"] == doc["size"][1],
                "surface track must match canvas dimensions"
            );
            ensure!(
                spec.get("surface").is_none() && spec.get("clone").is_none(),
                "mesh track already defines its surface"
            );
            None
        } else {
            Some(plane::Plane::new(&track, spec)?)
        };
        let mut prior = Vec::with_capacity(frames.len());
        let mut last = None;
        for (i, f) in frames.iter().enumerate() {
            ensure!(
                f["frame"] == first + i as i64,
                "non-consecutive track frames"
            );
            let confidence = f[if mesh { "support" } else { "confidence" }]
                .as_f64()
                .context("missing tracking confidence")?;
            ensure!((0.0..=1.).contains(&confidence), "invalid track confidence");
            if f["status"] != "lost" && confidence >= threshold {
                ensure!(mesh || f["status"] == "tracked", "invalid tracking status");
                last = Some(i);
            }
            prior.push(last);
        }
        let deformation = spec["cloth"]["deformation"].as_f64().unwrap_or(1.);
        ensure!(
            (0.0..=1.).contains(&deformation),
            "invalid cloth deformation"
        );
        Ok(Self {
            time: Time::new(spec, doc, base, source)?,
            first,
            track,
            prior,
            hold,
            plane,
            deformation,
        })
    }

    fn usable(&self, i: usize) -> bool {
        self.prior.get(i) == Some(&Some(i))
    }

    pub fn sample(&self, delta: u32, uv: [f64; 2]) -> Result<PinSample> {
        let (time, clock) = self.time.at(delta);
        let mut out = PinSample {
            clock,
            point: None,
            status: "outside_track".into(),
            confidence: if self.plane.is_none() {
                Value::from(0)
            } else {
                Value::Null
            },
        };
        let Some(current) = (time.floor() as i64)
            .checked_sub(self.first)
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| *i < self.prior.len())
        else {
            return Ok(out);
        };
        let row = &self.track["frames"][current];
        let score = if self.plane.is_none() {
            "support"
        } else {
            "confidence"
        };
        out.confidence = row[score].clone();
        let held = !self.usable(current);
        let Some(index) = self.prior[current].filter(|_| !held || self.hold) else {
            out.status = row["reason"].as_str().unwrap_or("low_confidence").into();
            return Ok(out);
        };
        let phase = if !held && self.usable(index + 1) {
            time - (self.first + current as i64) as f64
        } else {
            0.
        };
        if phase != 0. {
            let a = row[score].as_f64().context("invalid tracking score")?;
            let b = self.track["frames"][index + 1][score]
                .as_f64()
                .context("invalid tracking score")?;
            out.confidence = Value::from(a + (b - a) * phase);
        }
        let uv = DVec2::from(uv);
        ensure!(
            uv.min_element() >= 0. && uv.max_element() <= 1.,
            "invalid UV coordinates"
        );
        let point = match &self.plane {
            Some(plane) => Some(plane.sample(self, index, phase, uv)?),
            None => surface::sample(&self.track, index, phase, uv, self.deformation)?,
        };
        out.status = match point {
            None => "occluded",
            Some(_) if held => "held",
            Some(_) => "ok",
        }
        .into();
        out.point = point.map(|p| p.to_array());
        Ok(out)
    }
}

// Invert the perspective divide over the fixed top-left to bottom-right
// diagonal. Planar pins and non-depth meshes use the same corner weights.
fn project(points: &[DVec2], cols: usize, rows: usize, uv: DVec2, mesh: bool) -> Result<DVec2> {
    let [tl, tr, br, bl] = [
        points[0],
        points[cols - 1],
        points[rows * cols - 1],
        points[(rows - 1) * cols],
    ];
    let x = tr - br;
    let y = bl - br;
    let r = tl - tr - bl + br;
    let det = x.perp_dot(y);
    ensure!(det != 0., "degenerate outer corners");
    let a = r.perp_dot(y) / det;
    let b = x.perp_dot(r) / det;
    let mut sum = DVec2::ZERO;
    let mut total = 0.;
    for (i, w) in triangle(cols, rows, uv) {
        let weight = w
            * (1.
                + a * (i % cols) as f64 / (cols - 1) as f64
                + b * (i / cols) as f64 / (rows - 1) as f64);
        let p = if mesh {
            (points[i] * 256. + DVec2::splat(0.5)).floor() / 256. + DVec2::splat(0.5)
        } else {
            points[i]
        };
        sum += weight * p;
        total += weight;
    }
    ensure!(
        total > 0. && sum.is_finite(),
        "material point crosses the projective horizon"
    );
    Ok(sum / total)
}

fn triangle(cols: usize, rows: usize, uv: DVec2) -> [(usize, f64); 3] {
    let x = uv.x * (cols - 1) as f64;
    let y = uv.y * (rows - 1) as f64;
    let i = (x as usize).min(cols - 2);
    let j = (y as usize).min(rows - 2);
    let (u, v) = (x - i as f64, y - j as f64);
    let at = j * cols + i;
    [
        (at, 1. - u.max(v)),
        (at + cols + 1, u.min(v)),
        (at + if u > v { 1 } else { cols }, (u - v).abs()),
    ]
}

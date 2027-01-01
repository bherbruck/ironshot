//! The tracked UV chart is a rectilinear field of signed offsets. Raster
//! sampling adds that offset. Projecting an artwork point solves the inverse.
use super::{Context, DVec2, Result, Value, Vec2, Vec3, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};

#[derive(Clone, Copy)]
struct Sample {
    offset: DVec2,
    light: Vec3,
    height: f32,
}

pub(super) struct Cloth {
    axis: usize,
    samples: Vec<Sample>,
    dense_axis: usize,
    // Each dense texel stores squared light amplitude and signed height.
    dense: Vec<Vec2>,
}

fn axis(cloth: &Value) -> Result<usize> {
    cloth["axis"]
        .as_u64()
        .filter(|x| (9..=129).contains(x))
        .map(|n| n as usize)
        .context("cloth axis must be 9..=129")
}

fn dense_axis(cloth: &Value, axis: usize) -> Result<usize> {
    cloth["height_axis"]
        .as_u64()
        .filter(|x| *x > axis as u64 && *x <= 513)
        .map(|n| n as usize)
        .context("invalid dense cloth axis")
}

fn decode(value: &Value, count: usize) -> Result<Vec<u8>> {
    let text = value
        .as_str()
        .filter(|s| s.len() == 4 * count.div_ceil(3))
        .context("invalid dense cloth length")?;
    let bytes = STANDARD
        .decode(text)
        .context("invalid dense cloth encoding")?;
    ensure!(bytes.len() == count, "invalid dense cloth data");
    Ok(bytes)
}

fn field(value: &Value, n: usize) -> Result<Vec<Sample>> {
    let entries = value
        .as_array()
        .filter(|a| a.len() == n * n * 6)
        .context("expected six values per cloth sample")?;
    let mut samples = Vec::with_capacity(n * n);
    for (i, item) in entries.as_chunks::<6>().0.iter().enumerate() {
        let get = |k: usize, lo: i64, hi: i64| {
            item[k]
                .as_i64()
                .filter(|x| (lo..=hi).contains(x))
                .context("invalid cloth channel")
        };
        let u = get(0, -4096, 4096)?;
        let v = get(1, -4096, 4096)?;
        let gain = get(2, 0, 16384)?;
        let sheen = get(3, 0, 4096)?;
        let visibility = get(4, 0, 4096)?;
        let height = get(5, -16384, 16384)?;
        let (x, y) = (i % n, i / n);
        ensure!(
            (u == 0 || (x != 0 && x < n - 1)) && (v == 0 || (y != 0 && y < n - 1)),
            "cloth displaces its outer boundary"
        );
        samples.push(Sample {
            offset: DVec2::new(u as f64, v as f64) / 32768.,
            light: Vec3::new(gain as f32, sheen as f32, visibility as f32) / 4096.,
            height: height as f32 / 32768.,
        });
    }
    // Require the symmetric part of the warp Jacobian to remain positive
    // at every cell corner, including the 14% minimum compression margin.
    let margin = 0.86 / (n - 1) as f64;
    let delta = |i: usize, step: usize| samples[i + step].offset - samples[i].offset;
    for y in 0..n - 1 {
        for x in 0..n - 1 {
            let i = y * n + x;
            for dx in [delta(i, 1), delta(i + n, 1)] {
                for dy in [delta(i, n), delta(i + 1, n)] {
                    let shear = dx.y + dy.x;
                    ensure!(
                        dx.x + margin > 0.
                            && 4. * (dx.x + margin) * (dy.y + margin) > shear * shear,
                        "non-monotone cloth warp"
                    );
                }
            }
        }
    }
    Ok(samples)
}

fn taps(uv: DVec2, n: usize) -> [(usize, f64); 4] {
    let p = uv.clamp(DVec2::ZERO, DVec2::ONE) * (n - 1) as f64;
    let x = (p.x as usize).min(n - 2);
    let y = (p.y as usize).min(n - 2);
    let i = y * n + x;
    let (u, v) = (p.x - x as f64, p.y - y as f64);
    [
        (i, (1. - u) * (1. - v)),
        (i + 1, u * (1. - v)),
        (i + n, (1. - u) * v),
        (i + n + 1, u * v),
    ]
}

impl Cloth {
    pub(super) fn validate(cloth: &Value, frames: &[Value], vertex_count: usize) -> Result<()> {
        let n = axis(cloth)?;
        let m = dense_axis(cloth, n)?;
        ensure!(
            cloth.as_object().is_some_and(|c| c.len() == 6)
                && matches!(cloth["source"].as_str(), Some("depth" | "depth+normals")),
            "invalid cloth source"
        );
        for key in ["fields", "heights", "gains"] {
            ensure!(
                cloth[key]
                    .as_array()
                    .is_some_and(|a| a.len() == frames.len()),
                "missing cloth {key} for a frame"
            );
        }
        let live = frames
            .iter()
            .filter(|frame| frame["status"] != "lost")
            .count() as u64;
        let base = (9 + 2 * vertex_count + 6 * n * n) as u64;
        ensure!(
            live * base <= 4_194_304 && live * (base + 1 + (m * m) as u64) <= 16_777_216,
            "cloth exceeds surface data budget"
        );
        for (i, frame) in frames.iter().enumerate() {
            let [samples, heights, gain] = ["fields", "heights", "gains"].map(|k| &cloth[k][i]);
            if frame["status"] == "lost" {
                ensure!(
                    samples.is_null() && heights.is_null() && gain.is_null(),
                    "lost frame must have null cloth data"
                );
                continue;
            }
            field(samples, n)?;
            let data = decode(heights, 2 * m * m)?;
            ensure!(
                data.as_chunks::<2>()
                    .0
                    .iter()
                    .all(|&bytes| (-16384..=16384).contains(&i16::from_le_bytes(bytes))),
                "invalid dense cloth height"
            );
            decode(gain, m * m)?;
        }
        Ok(())
    }

    pub(super) fn new(
        cloth: &Value,
        index: usize,
        next: usize,
        t: f64,
        strength: f64,
    ) -> Result<Self> {
        let axis = axis(cloth)?;
        let mut samples = field(&cloth["fields"][index], axis)?;
        if index != next {
            for (a, b) in samples.iter_mut().zip(field(&cloth["fields"][next], axis)?) {
                a.offset += (b.offset - a.offset) * t;
                a.light = a.light.lerp(b.light, t as f32);
                a.height += (b.height - a.height) * t as f32;
            }
        }
        for s in &mut samples {
            s.offset *= strength;
        }
        let dense_axis = dense_axis(cloth, axis)?;
        let frame = |i: usize| -> Result<Vec<Vec2>> {
            let count = dense_axis * dense_axis;
            let heights = decode(&cloth["heights"][i], 2 * count)?;
            Ok(decode(&cloth["gains"][i], count)?
                .into_iter()
                .zip(heights.as_chunks::<2>().0)
                .map(|(byte, &height)| {
                    let amplitude = f32::from(byte) / 192.;
                    Vec2::new(
                        amplitude * amplitude,
                        f32::from(i16::from_le_bytes(height)) / 32768.,
                    )
                })
                .collect())
        };
        let mut dense = frame(index)?;
        if index != next {
            for (a, b) in dense.iter_mut().zip(frame(next)?) {
                *a = a.lerp(b, t as f32);
            }
        }
        Ok(Self {
            axis,
            samples,
            dense_axis,
            dense,
        })
    }

    fn coarse_weight(&self, footprint: f32) -> f32 {
        let width = footprint * (self.dense_axis - 1) as f32;
        let t = ((width - 0.65) / 0.85).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }

    pub(super) fn artwork(&self, uv: DVec2) -> Vec2 {
        let mut p = uv;
        for (i, w) in taps(uv, self.axis) {
            p += self.samples[i].offset * w;
        }
        p.as_vec2()
    }

    // Blend light gradients with the slope of the baked height map. Compute
    // gradients in UV units so changing either grid size preserves the tilt.
    pub(super) fn slope(&self, uv: DVec2, footprint: f32, relief: f32) -> Vec2 {
        let coarse = (self.axis - 1) as f32;
        let fine = (self.dense_axis - 1) as f32;
        let detail = relief * (1. - self.coarse_weight(footprint));
        let low = |p| {
            let mut sample = 0.;
            for (i, w) in taps(p, self.axis) {
                let s = self.samples[i];
                sample += (w as f32)
                    * (s.light.x * (1. - relief) + s.height * 0.5 * coarse * (relief - detail));
            }
            sample
        };
        let high = |p| {
            taps(p, self.dense_axis)
                .into_iter()
                .map(|(i, w)| self.dense[i].y * w as f32)
                .sum::<f32>()
        };
        let derivative = |axis: DVec2| {
            let d = axis / f64::from(coarse);
            let mut g = low(uv - d) - low(uv + d);
            if detail > 0. {
                let d = axis / f64::from(fine);
                g += 0.5 * fine * detail * (high(uv - d) - high(uv + d));
            }
            g
        };
        Vec2::new(derivative(DVec2::X), derivative(DVec2::Y))
    }

    pub(super) fn resolve(&self, uv: DVec2, footprint: f32) -> (Vec2, Vec3) {
        let mut st = uv;
        let mut light = Vec3::ZERO;
        for (i, w) in taps(uv, self.axis) {
            st += self.samples[i].offset * w;
            light += self.samples[i].light * (w as f32);
        }
        // Retire dense gain when a single pixel covers several detail cells.
        let t = self.coarse_weight(footprint);
        let gain = if t < 1. {
            let fine: f32 = taps(uv, self.dense_axis)
                .into_iter()
                .map(|(i, w)| self.dense[i].x * w as f32)
                .sum();
            fine + (light.x - fine) * t
        } else {
            light.x
        };
        light.y *= (gain / light.x.max(0.001)).min(1.);
        light.x = gain;
        (st.as_vec2().clamp(Vec2::ZERO, Vec2::ONE), light)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn unwarp(&self, target: DVec2) -> Option<DVec2> {
        let residual = |p: DVec2| {
            let mut e = p - target;
            for (i, w) in taps(p, self.axis) {
                e += self.samples[i].offset * w;
            }
            e
        };
        let mut p = target;
        for _ in 0..8 {
            let delta = residual(p);
            if delta.abs().max_element() < 1e-9 {
                return Some(p);
            }
            p = (p - delta).clamp(DVec2::ZERO, DVec2::ONE);
        }
        // For a fixed y the warp is monotone and piecewise linear in x.
        // Solve x exactly in its cell, then bracket the remaining y error.
        let span = (self.axis - 1) as f64;
        let (mut lower, mut upper) = (0., 1.);
        for _ in 0..40 {
            let y = (lower + upper) * 0.5;
            let at = |i: usize| residual(DVec2::new(i as f64 / span, y)).x;
            let (mut lo, mut hi) = (0, self.axis - 1);
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if at(mid) < 0. {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let a = at(lo);
            let x = (lo as f64 - a / (at(hi) - a)) / span;
            let p = DVec2::new(x, y);
            let e = residual(p);
            if e.abs().max_element() < 1e-9 {
                return Some(p);
            }
            if e.y < 0. {
                lower = y;
            } else {
                upper = y;
            }
        }
        None
    }
}

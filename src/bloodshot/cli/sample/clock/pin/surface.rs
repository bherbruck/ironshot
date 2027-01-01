//! Sample a tracked surface before applying layer transforms.
use super::*;

pub(super) fn sample(
    track: &Value,
    index: usize,
    phase: f64,
    uv: DVec2,
    strength: f64,
) -> Result<Option<DVec2>> {
    let dimension = |s: &str| -> Result<usize> {
        let n = track["grid"][s]
            .as_u64()
            .filter(|n| (2..=1024).contains(n))
            .context("invalid surface dimensions")?;
        Ok(n as usize)
    };
    let (cols, rows) = (dimension("cols")?, dimension("rows")?);
    let uv = unwarp(track, index, phase, uv, strength)?;
    let frames = &track["frames"];
    let verts = |i: usize| {
        frames[i]["vertices"]
            .as_array()
            .filter(|v| v.len() == cols * rows)
            .context("invalid track vertices")
    };
    let a = verts(index)?;
    let b = if phase == 0. { a } else { verts(index + 1)? };
    let point = |v: &Value| -> Result<DVec2> {
        Ok(DVec2::new(
            v[0].as_f64().context("missing vertex x")?,
            v[1].as_f64().context("missing vertex y")?,
        ))
    };
    let mut points = Vec::with_capacity(a.len());
    for (p, q) in a.iter().zip(b) {
        let p = point(p)?;
        points.push(p + (point(q)? - p) * phase);
    }
    let Some(depths) = track.get("depths") else {
        return Ok(Some(project(&points, cols, rows, uv, true)?));
    };
    let mut z = Vec::with_capacity(a.len());
    for (k, p) in points.iter_mut().enumerate() {
        *p = p.map(|v| (v * 256.).round_ties_even() / 256. + 0.5);
        let depth = |i: usize| depths[i][k].as_f64().context("missing surface depth");
        let d = depth(index)?;
        z.push(if phase != 0. {
            d + (depth(index + 1)? - d) * phase
        } else {
            d
        });
    }
    let mut point = DVec2::ZERO;
    for (idx, w) in triangle(cols, rows, uv) {
        point += points[idx] * w;
    }
    let mut nearest = f64::NEG_INFINITY;
    let mut visible = false;
    for j in 0..rows - 1 {
        for i in 0..cols - 1 {
            let a = j * cols + i;
            let br = a + cols + 1;
            for (b, c) in [(a + 1, br), (br, a + cols)] {
                let x = points[b] - points[a];
                let y = points[c] - points[a];
                let det = x.perp_dot(y);
                if det == 0. {
                    continue;
                }
                let d = point - points[a];
                let s = d.perp_dot(y) / det;
                let t = x.perp_dot(d) / det;
                let r = 1. - s - t;
                if r.min(s).min(t) < -1e-8 {
                    continue;
                }
                let depth = r * z[a] + s * z[b] + t * z[c];
                if depth < nearest {
                    continue;
                }
                nearest = depth;
                let du = s + if c == br { t } else { 0. };
                let dv = t + if b == br { s } else { 0. };
                let sample = DVec2::new(
                    (i as f64 + du) / (cols - 1) as f64,
                    (j as f64 + dv) / (rows - 1) as f64,
                );
                visible = det > 0. && (sample - uv).abs().max_element() <= 1e-6;
            }
        }
    }
    Ok(visible.then_some(point))
}

// Bilinear cloth displacements are measured in 1/32768 UV increments.
fn unwarp(track: &Value, index: usize, phase: f64, target: DVec2, strength: f64) -> Result<DVec2> {
    let Some(cloth) = track.get("cloth") else {
        return Ok(target);
    };
    if strength == 0. {
        return Ok(target);
    }
    let n = cloth["axis"]
        .as_u64()
        .filter(|v| (2..=1024).contains(v))
        .context("invalid cloth grid")? as usize;
    let fields = &cloth["fields"];
    let get = |k: usize| -> Result<f64> {
        let a = fields[index][k].as_f64().context("missing cloth data")?;
        if phase == 0. {
            return Ok(a);
        }
        let b = fields[index + 1][k]
            .as_f64()
            .context("missing cloth data")?;
        Ok(a + (b - a) * phase)
    };
    let span = (n - 1) as f64;
    let residual = |p: DVec2| -> Result<DVec2> {
        let x = p.x * span;
        let y = p.y * span;
        let i = (x as usize).min(n - 2);
        let j = (y as usize).min(n - 2);
        let (s, t) = (x - i as f64, y - j as f64);
        let weights = [(1. - s) * (1. - t), s * (1. - t), (1. - s) * t, s * t];
        let mut offset = DVec2::ZERO;
        for (w, step) in weights.into_iter().zip([0, 1, n, n + 1]) {
            let k = 6 * (j * n + i + step);
            offset += DVec2::new(get(k)?, get(k + 1)?) * w;
        }
        Ok(p + offset * strength / 32768. - target)
    };
    let mut p = target;
    for _ in 0..8 {
        let e = residual(p)?;
        if e.abs().max_element() < 1e-9 {
            return Ok(p);
        }
        p = (p - e).clamp(DVec2::ZERO, DVec2::ONE);
    }
    // The mapping is piecewise linear along each row. Bisect to the
    // matching cell, then invert the horizontal interpolation directly.
    let (mut bottom, mut top) = (0., 1.);
    for _ in 0..40 {
        let y = (bottom + top) * 0.5;
        let at = |i: usize| residual(DVec2::new(i as f64 / span, y)).map(|e| e.x);
        let (mut lo, mut hi) = (0, n - 1);
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if at(mid)? < 0. { lo = mid } else { hi = mid }
        }
        let a = at(lo)?;
        let x = (lo as f64 - a / (at(hi)? - a)) / span;
        let p = DVec2::new(x, y);
        let e = residual(p)?;
        if e.abs().max_element() < 1e-9 {
            return Ok(p);
        }
        if e.y < 0. { bottom = y } else { top = y }
    }
    bail!("cannot locate point on cloth")
}

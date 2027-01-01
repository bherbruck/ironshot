use super::*;
use crate::plate::transform::Curve;
use ironshot::glam::DMat3;

pub(super) struct Plane {
    corners: [DVec2; 4],
    offsets: Option<[[Curve; 2]; 4]>,
    patch: Option<(DVec2, f64)>,
    reference: usize,
}

fn rect(start: DVec2, size: DVec2) -> [DVec2; 4] {
    [
        start,
        start + DVec2::X * size.x,
        start + size,
        start + DVec2::Y * size.y,
    ]
}

fn winding(points: [DVec2; 4]) -> Result<f64> {
    let mut sign = 0.;
    for i in 0..4 {
        let a = points[i] - points[(i + 3) % 4];
        let b = points[(i + 1) % 4] - points[i];
        let z = a.perp_dot(b);
        ensure!(
            z * z > 1e-24 * a.length_squared() * b.length_squared() && sign * z >= 0.,
            "pin needs a strictly convex quad"
        );
        sign = z.signum();
    }
    Ok(sign)
}

fn motion(row: &Value) -> Result<DMat3> {
    let rows: [[f64; 3]; 3] = serde_json::from_value(row["motion"].clone())?;
    let m = DMat3::from_cols_array_2d(&rows).transpose();
    ensure!(
        rows[2][2] == 1. && m.determinant().is_finite() && m.determinant() != 0.,
        "invalid pin motion"
    );
    Ok(m)
}

impl Plane {
    pub fn new(track: &Value, spec: &Value) -> Result<Self> {
        ensure!(
            track["version"] == 1
                && matches!(
                    track["model"].as_str(),
                    Some("homography" | "affine" | "translation" | "similarity")
                ),
            "invalid planar track"
        );
        let n = |v: &Value| v.as_f64().context("expected a track coordinate");
        let size = DVec2::new(n(&track["width"])?, n(&track["height"])?);
        let origin = track["from"].as_i64().context("missing track start")?;
        let reference = track["reference"].as_i64().unwrap_or(origin);
        ensure!(
            reference >= origin && reference < track["to"].as_i64().context("missing track end")?,
            "invalid track reference"
        );
        let patch = if let Some(p) = spec.get("clone") {
            ensure!(
                spec.get("plate").is_some() && spec.get("surface").is_none(),
                "cloning requires a plate without a surface"
            );
            let offset = DVec2::from(serde_json::from_value::<[f64; 2]>(p["offset"].clone())?);
            let sigma = p["smooth"].as_f64().unwrap_or(0.);
            ensure!(
                offset.abs().cmplt(size).all() && (0.0..=12.).contains(&sigma),
                "invalid clone patch"
            );
            Some((offset, sigma))
        } else {
            None
        };
        let mut corners = if let Some((offset, _)) = patch {
            rect(offset, size)
        } else if let Some(surface) = spec.get("surface") {
            serde_json::from_value::<[[f64; 2]; 4]>(surface["corners"].clone())?.map(DVec2::from)
        } else {
            let r = &track["roi"];
            let start = DVec2::new(n(&r["x"])?, n(&r["y"])?);
            let extent = DVec2::new(n(&r["w"])?, n(&r["h"])?);
            ensure!(
                start.min_element() >= 0.
                    && extent.min_element() > 0.
                    && (start + extent).cmple(size).all(),
                "invalid tracked rectangle"
            );
            rect(start, extent)
        };
        for p in &mut corners {
            ensure!(
                p.abs().max_element() <= 65536.,
                "pin corner outside supported range"
            );
            *p = p.as_vec2().as_dvec2();
        }
        winding(corners)?;
        let offsets = spec["surface"]
            .get("offsets")
            .map(|v| serde_json::from_value::<[[Curve; 2]; 4]>(v.clone()))
            .transpose()?;
        if let Some(curves) = &offsets {
            for curve in curves.iter().flatten() {
                curve.validate(-65536.0..=65536.)?;
            }
        }
        Ok(Self {
            corners,
            offsets,
            patch,
            reference: (reference - origin) as usize,
        })
    }

    // Smooth the displacement in the moving patch's local coordinates.
    // Clamp to the contiguous usable span at tracking losses.
    fn residual(&self, binding: &Binding, i: usize, offset: DVec2, sigma: f64) -> Result<DMat3> {
        let radius = (3. * sigma).ceil() as i32;
        let mut lo = i;
        let mut hi = i;
        for _ in 0..radius {
            if lo > 0 && binding.usable(lo - 1) {
                lo -= 1;
            }
            if binding.usable(hi + 1) {
                hi += 1;
            }
        }
        let t = DMat3::from_translation(offset);
        let inv = DMat3::from_translation(-offset);
        let mut avg = DMat3::ZERO;
        let mut total = 0.;
        for step in -radius..=radius {
            let sample = i.saturating_add_signed(step as isize).clamp(lo, hi);
            let m = motion(&binding.track["frames"][sample])?;
            let r = m * t * m.inverse() * inv;
            ensure!(r.z_axis.z.abs() > 1e-12, "singular clone offset");
            let weight = if step == 0 {
                1.
            } else {
                (-0.5 * (f64::from(step) / sigma).powi(2)).exp()
            };
            avg += r * (weight / r.z_axis.z);
            total += weight;
        }
        Ok(avg * (1. / total))
    }

    fn projected(&self, binding: &Binding, index: usize) -> Result<[DVec2; 4]> {
        let matrix = match self.patch {
            Some(_) if index == self.reference => return Ok(self.corners),
            Some((offset, sigma)) => self.residual(binding, index, offset, sigma)?,
            None => motion(&binding.track["frames"][index])?,
        };
        let mut points = self.corners;
        let mut sign = 0.;
        for point in &mut points {
            let center = DVec2::splat(0.5);
            let h = matrix * (*point - center).extend(1.);
            ensure!(
                h.is_finite() && h.z.abs() >= 1e-12 && sign * h.z >= 0.,
                "pin crosses projective horizon"
            );
            sign = h.z.signum();
            let p = h.truncate() / h.z;
            ensure!(p.abs().max_element() <= 1e30, "unbounded pin projection");
            *point = (p + center).as_vec2().as_dvec2();
        }
        Ok(points)
    }

    pub fn sample(&self, binding: &Binding, i: usize, phase: f64, uv: DVec2) -> Result<DVec2> {
        let mut points = self.projected(binding, i)?;
        if phase != 0. {
            let next = self.projected(binding, i + 1)?;
            for (p, q) in points.iter_mut().zip(next) {
                *p = (p.as_vec2() + (q.as_vec2() - p.as_vec2()) * phase as f32).as_dvec2();
            }
        }
        let sign = winding(points)?;
        if let Some(offsets) = &self.offsets {
            let tick = binding.first as f64 + i as f64 + phase;
            for (p, [dx, dy]) in points.iter_mut().zip(offsets) {
                *p = (*p + DVec2::new(f64::from(dx.sample(tick)), f64::from(dy.sample(tick))))
                    .as_vec2()
                    .as_dvec2();
            }
            ensure!(winding(points)? == sign, "corrected pin flips orientation");
        }
        points.swap(2, 3);
        project(&points, 2, 2, uv, false)
    }
}

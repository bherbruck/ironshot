use super::{Cloth, Context, DVec2, Result, Value, ensure};
mod sweep;

#[derive(Clone, Copy)]
pub(super) struct Grid {
    cols: usize,
    rows: usize,
}

impl Grid {
    pub(super) fn new(track: &Value) -> Result<Self> {
        let axis = |key: &str| {
            track["grid"][key]
                .as_u64()
                .filter(|n| (2..=17).contains(n))
                .map(|n| n as usize)
                .context("surface grid axes must be integers in 2..=17")
        };
        Ok(Self {
            cols: axis("cols")?,
            rows: axis("rows")?,
        })
    }

    pub(super) fn axis(self) -> usize {
        2 * (self.cols.max(self.rows) - 1)
    }

    pub(super) fn points(self, value: &Value) -> Result<Vec<DVec2>> {
        let values = value
            .as_array()
            .filter(|v| v.len() == self.rows * self.cols)
            .context("surface vertex count does not match grid")?;
        values
            .iter()
            .map(|v| {
                let pair = v
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .context("expected a surface [x,y] pair")?;
                let p = DVec2::new(
                    pair[0].as_f64().context("invalid surface x")?,
                    pair[1].as_f64().context("invalid surface y")?,
                );
                ensure!(
                    p.abs().max_element() <= 65536.,
                    "surface coordinates must lie within ±65536 pixels"
                );
                Ok(p)
            })
            .collect()
    }

    pub(super) fn depths(self, value: &Value) -> Result<Vec<f64>> {
        value
            .as_array()
            .filter(|v| v.len() == self.cols * self.rows)
            .context("invalid surface depth count")?
            .iter()
            .map(|v| {
                v.as_f64()
                    .filter(|z| (0.0..=1.).contains(z))
                    .context("expected surface depth in 0..=1")
            })
            .collect()
    }

    pub(super) fn uv(self, i: usize) -> DVec2 {
        DVec2::new(
            (i % self.cols) as f64 / (self.cols - 1) as f64,
            (i / self.cols) as f64 / (self.rows - 1) as f64,
        )
    }

    pub(super) fn triangles(self) -> impl Iterator<Item = [usize; 3]> {
        (0..self.rows - 1).flat_map(move |y| {
            (0..self.cols - 1).flat_map(move |x| {
                let tl = y * self.cols + x;
                let br = tl + self.cols + 1;
                [[tl, tl + 1, br], [tl, br, br - 1]]
            })
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn weights(self, uv: DVec2) -> [(usize, f64); 3] {
        let x = uv.x * (self.cols - 1) as f64;
        let y = uv.y * (self.rows - 1) as f64;
        let i = (x as usize).min(self.cols - 2);
        let j = (y as usize).min(self.rows - 2);
        let (u, v) = (x - i as f64, y - j as f64);
        let tl = j * self.cols + i;
        [
            (tl, 1. - u.max(v)),
            (tl + self.cols + 1, u.min(v)),
            (tl + if u > v { 1 } else { self.cols }, (u - v).abs()),
        ]
    }

    // The four outer corners determine projective weights. The interpolated
    // interior vertices remain on the tracked surface, including local bends.
    pub(super) fn perspective(self, points: &[DVec2]) -> Result<DVec2> {
        let tl = points[0];
        let tr = points[self.cols - 1];
        let bl = points[points.len() - self.cols];
        let br = points[points.len() - 1];
        let x = tr - br;
        let y = bl - br;
        let h = tl - tr - bl + br;
        let det = x.perp_dot(y);
        ensure!(det < 0., "degenerate surface corners");
        let slope = DVec2::new(h.perp_dot(y), x.perp_dot(h)) / det;
        let low = 1. + slope.min(DVec2::ZERO).element_sum();
        let high = 1. + slope.max(DVec2::ZERO).element_sum();
        ensure!(
            low > 0. && high <= 1024. * low,
            "surface crosses the projective horizon"
        );
        Ok(slope)
    }

    fn perimeter(self) -> Vec<usize> {
        let last = self.cols * self.rows - 1;
        let mut ids = Vec::with_capacity(2 * (self.cols + self.rows) - 4);
        ids.extend(0..self.cols - 1);
        ids.extend((1..self.rows).map(|i| i * self.cols - 1));
        ids.extend((0..self.cols - 1).map(|i| last - i));
        ids.extend((1..self.rows).rev().map(|i| i * self.cols));
        ids
    }

    pub(super) fn embedded(self, points: &[DVec2]) -> Result<()> {
        for tri in self.triangles() {
            let [a, b, c] = tri.map(|k| points[k]);
            let area = (b - a).perp_dot(c - a);
            let longest = a
                .distance_squared(b)
                .max(a.distance_squared(c))
                .max(b.distance_squared(c));
            ensure!(
                area > 0. && area * area * 1024. >= longest,
                "folded or subpixel surface triangle"
            );
        }
        sweep::perimeter(&self.perimeter(), points, None)
    }

    fn reference(self, track: &Value) -> Result<Vec<DVec2>> {
        let grid = &track["grid"];
        ensure!(
            grid.as_object().is_some_and(|g| g.len() == 6)
                && grid["coordinates"] == "pixel_centers_0_based"
                && grid["order"] == "row_major_top_down"
                && grid["diagonal"] == "tl_br",
            "expected row-major pixel centers with TL-BR diagonals"
        );
        let p = self.points(&grid["reference"])?;
        let canvas = DVec2::new(
            track["width"].as_f64().context("missing surface width")?,
            track["height"].as_f64().context("missing surface height")?,
        );
        let first = p[0];
        let last = p[p.len() - 1];
        ensure!(
            first.min_element() >= 0.
                && first.cmplt(last).all()
                && last.cmple(canvas - DVec2::ONE).all(),
            "invalid surface reference rectangle"
        );
        for (i, &point) in p.iter().enumerate() {
            let expected = first + (last - first) * self.uv(i);
            ensure!(
                point.x == p[i % self.cols].x
                    && point.y == p[i / self.cols * self.cols].y
                    && point.abs_diff_eq(expected, 1e-6),
                "expected a regular surface reference grid"
            );
        }
        Ok(p)
    }
}

pub(super) fn validate(track: &Value) -> Result<()> {
    ensure!(
        track["version"] == 1 && track["model"] == "surface",
        "expected a version 1 surface track"
    );
    let grid = Grid::new(track)?;
    let reference = grid.reference(track)?;
    let frames = track["frames"]
        .as_array()
        .filter(|a| (2..=10000).contains(&a.len()))
        .context("invalid surface frame count")?;
    let n = grid.cols * grid.rows;
    let depths = track
        .get("depths")
        .map(|v| {
            v.as_array()
                .filter(|d| d.len() == frames.len())
                .context("expected one depth row per frame")
        })
        .transpose()?;
    let stride = if depths.is_some() { 3 } else { 2 };
    ensure!(
        frames.len() * stride * (n + 1) <= 4_194_304,
        "surface track exceeds data budget"
    );
    let mut prev: Option<Vec<DVec2>> = None;
    let perimeter = grid.perimeter();
    for (i, frame) in frames.iter().enumerate() {
        let lost = frame["status"] == "lost";
        let fixed = frame["status"] == "reference";
        if let Some(conf) = frame.get("confidence") {
            let conf = conf
                .as_array()
                .filter(|a| a.len() == n)
                .context("invalid surface confidence count")?;
            ensure!(
                conf.iter()
                    .all(|v| v.as_f64().is_some_and(|x| (0.0..=1.).contains(&x)
                        && (!lost || x == 0.)
                        && (!fixed || x == 1.))),
                "invalid surface vertex confidence"
            );
        }
        if lost {
            ensure!(
                frame["vertices"].is_null() && depths.is_none_or(|z| z[i].is_null()),
                "lost surface frame must have null vertices and depth"
            );
            prev = None;
            continue;
        }
        let points = grid.points(&frame["vertices"])?;
        if let Some(z) = depths {
            let z = grid.depths(&z[i])?;
            if z.iter().all(|&d| d == z[0]) {
                grid.embedded(&points)?;
            }
        } else {
            ensure!(
                !fixed || points == reference,
                "surface reference vertices do not match the reference grid"
            );
            grid.perspective(&points)?;
            for tri in grid.triangles() {
                let [a, b, c] = tri.map(|k| reference[k]);
                let area = (b - a).perp_dot(c - a);
                let min = sweep::minimum(tri, &points, prev.as_deref());
                ensure!(
                    area > 0. && 100. * min >= 14. * area,
                    "surface folds or compresses below 14% of reference area at frame {i}"
                );
            }
            sweep::perimeter(&perimeter, &points, prev.as_deref())?;
            prev = Some(points);
        }
    }
    if let Some(cloth) = track.get("cloth") {
        Cloth::validate(cloth, frames, n)?;
    }
    Ok(())
}

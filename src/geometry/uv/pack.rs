//! Oriented chart bounds and integer skyline packing.
use super::{Chart, DVec2, GeometryError, Invalid, UnwrapOptions};

// Test the edges of the convex hull as candidate bounding-box axes.
// For finely tessellated curves, sample the hull to bound preprocessing.
pub(super) fn oriented_bounds(tris: &[[DVec2; 3]]) -> (DVec2, DVec2, DVec2) {
    let mut points: Vec<_> = tris.iter().flatten().copied().collect();
    points.sort_unstable_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    let mut hull: Vec<DVec2> = Vec::new();
    for _ in 0..2 {
        let start = hull.len();
        for &p in &points {
            while hull.len() >= start + 2 {
                let n = hull.len();
                let v = hull[n - 1] - hull[n - 2];
                if v.perp_dot(p - hull[n - 2]) > 0. {
                    break;
                }
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
        points.reverse();
    }
    let mut best = f64::INFINITY;
    let mut result = (DVec2::X, DVec2::ZERO, DVec2::ZERO);
    for i in (0..hull.len()).step_by(hull.len().div_ceil(64).max(1)) {
        let Some(axis) = (hull[(i + 1) % hull.len()] - hull[i]).try_normalize() else {
            continue;
        };
        let mut lo = DVec2::splat(f64::INFINITY);
        let mut hi = -lo;
        for &p in &hull {
            let q = DVec2::new(axis.dot(p), axis.perp_dot(p));
            lo = lo.min(q);
            hi = hi.max(q);
        }
        let size = hi - lo;
        let area = size.x * size.y;
        if area < best {
            best = area;
            result = (axis, lo, size);
        }
    }
    result
}

#[derive(Clone, Copy, Default)]
pub(super) struct Placement {
    origin: DVec2,
    rotated: bool,
}

impl Placement {
    pub fn map(self, p: DVec2) -> DVec2 {
        self.origin + if self.rotated { p.perp() } else { p }
    }
}

#[derive(Clone, Copy)]
struct Span {
    start: u32,
    end: u32,
    y: u32,
}

fn attempt(
    charts: &[Chart],
    order: &[usize],
    opt: UnwrapOptions,
    scale: f64,
) -> Option<Vec<Placement>> {
    let mut skyline = vec![Span {
        start: 0,
        end: opt.width,
        y: 0,
    }];
    let mut placements = vec![Placement::default(); charts.len()];
    // An extra 1/1024 texel per side keeps the specified gutter intact
    // through conversion to normalized single-precision coordinates.
    let margin = f64::from(opt.padding) + 1. / 1024.;
    for &id in order {
        let size = charts[id].size * scale;
        let outer = (size + DVec2::splat(2. * margin)).ceil();
        let mut choice = None;
        for (i, span) in skyline.iter().enumerate() {
            for rotated in [false, true] {
                let (w, h) = if rotated {
                    (outer.y, outer.x)
                } else {
                    (outer.x, outer.y)
                };
                if w > f64::from(opt.width - span.start) || h > f64::from(opt.height - span.y) {
                    continue;
                }
                let end = span.start + w as u32;
                let y = skyline[i..]
                    .iter()
                    .take_while(|s| s.start < end)
                    .map(|s| s.y)
                    .max()?;
                let top = y + h as u32;
                if top > opt.height {
                    continue;
                }
                let rank = (top, span.start, rotated, i, end, y);
                if choice.is_none_or(|old| rank < old) {
                    choice = Some(rank);
                }
            }
        }
        let (top, x, rotated, i, end, y) = choice?;
        let center = DVec2::new(f64::from(end + x), f64::from(top + y)) * 0.5;
        let half = if rotated { size.perp() } else { size } * 0.5;
        placements[id] = Placement {
            origin: center - half,
            rotated,
        };

        let mut j = i;
        while j < skyline.len() && skyline[j].end <= end {
            j += 1;
        }
        if let Some(tail) = skyline.get_mut(j) {
            tail.start = end;
        }
        skyline.splice(
            i..j,
            [Span {
                start: x,
                end,
                y: top,
            }],
        );
        if i + 1 < skyline.len() && skyline[i + 1].y == top {
            skyline[i].end = skyline.remove(i + 1).end;
        }
        if i > 0 && skyline[i - 1].y == top {
            skyline[i - 1].end = skyline.remove(i).end;
        }
    }
    Some(placements)
}

pub(super) fn place(
    charts: &[Chart],
    opt: UnwrapOptions,
) -> Result<(f64, Vec<Placement>), GeometryError> {
    let mut order: Vec<_> = (0..charts.len()).collect();
    order.sort_by(|&i, &j| {
        let a = charts[i].size;
        let b = charts[j].size;
        b.max_element()
            .total_cmp(&a.max_element())
            .then(b.min_element().total_cmp(&a.min_element()))
    });
    let area = charts.iter().map(|c| c.size.x * c.size.y).sum::<f64>();
    let largest = charts[order[0]].size.max_element();
    let size = opt.size();
    let mut high = (size.x * size.y / area)
        .sqrt()
        .min(size.max_element() / largest);
    let mut low = 0.;
    let mut best = None;
    for _ in 0..24 {
        let scale = (low + high) * 0.5;
        if let Some(placements) = attempt(charts, &order, opt, scale) {
            best = Some(placements);
            low = scale;
        } else {
            high = scale;
        }
    }
    let placements = best.ok_or(Invalid(
        "UV atlas cannot fit islands and padding at this resolution",
    ))?;
    Ok((low, placements))
}

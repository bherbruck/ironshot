//! Continuous fold and border checks between successive good observations.
use super::{DVec2, Result, ensure};

#[derive(Clone, Copy)]
struct Motion {
    start: DVec2,
    delta: DVec2,
}

impl Motion {
    fn new(index: usize, current: &[DVec2], prior: Option<&[DVec2]>) -> Self {
        let start = current[index];
        Self {
            start,
            delta: prior.map_or(DVec2::ZERO, |p| p[index] - start),
        }
    }

    fn relative(self, other: Self) -> Self {
        Self {
            start: self.start - other.start,
            delta: self.delta - other.delta,
        }
    }

    fn at(self, t: f64) -> DVec2 {
        self.start + self.delta * t
    }
}

// Both the signed area and the endpoint dot product are quadratic in time.
fn area(a: Motion, b: Motion, c: Motion) -> [f64; 3] {
    let x = b.relative(a);
    let y = c.relative(a);
    [
        x.start.perp_dot(y.start),
        x.start.perp_dot(y.delta) + x.delta.perp_dot(y.start),
        x.delta.perp_dot(y.delta),
    ]
}

fn minimum_on_unit([c, b, a]: [f64; 3]) -> f64 {
    if b < 0. && b > -2. * a {
        c - b * b / (4. * a)
    } else {
        c.min(c + b + a)
    }
}

pub(super) fn minimum(tri: [usize; 3], current: &[DVec2], prior: Option<&[DVec2]>) -> f64 {
    let [a, b, c] = tri.map(|i| Motion::new(i, current, prior));
    minimum_on_unit(area(a, b, c))
}

fn touches(edge: [Motion; 2], point: Motion) -> bool {
    let [c, b, a] = area(edge[0], edge[1], point);
    let [left, right] = edge.map(|p| p.relative(point));
    let on_edge = |t: f64| (0.0..=1.).contains(&t) && left.at(t).dot(right.at(t)) <= 0.;
    if a == 0. {
        if b != 0. {
            return on_edge(-c / b);
        }
        // Collinear throughout the shutter. Test the smallest dot product.
        return c == 0.
            && minimum_on_unit([
                left.start.dot(right.start),
                left.start.dot(right.delta) + left.delta.dot(right.start),
                left.delta.dot(right.delta),
            ]) <= 0.;
    }
    let disc = b * b - 4. * a * c;
    if disc < 0. {
        return false;
    }
    let q = -0.5 * (b + disc.sqrt().copysign(b));
    on_edge(q / a) || (q != 0. && on_edge(c / q))
}

struct Edge {
    ends: [Motion; 2],
    lo: DVec2,
    hi: DVec2,
}

impl Edge {
    fn overlaps(&self, other: &Self, moving: bool) -> bool {
        if self.lo.cmpgt(other.hi).any() || other.lo.cmpgt(self.hi).any() {
            return false;
        }
        let [a, b] = self.ends;
        let [c, d] = other.ends;
        if area(a, b, c)[0] * area(a, b, d)[0] <= 0. && area(c, d, a)[0] * area(c, d, b)[0] <= 0. {
            // Swept boxes can intersect even when the current edges do not.
            let alo = a.start.min(b.start);
            let ahi = a.start.max(b.start);
            let blo = c.start.min(d.start);
            let bhi = c.start.max(d.start);
            if alo.cmple(bhi).all() && blo.cmple(ahi).all() {
                return true;
            }
        }
        moving
            && (touches(self.ends, c)
                || touches(self.ends, d)
                || touches(other.ends, a)
                || touches(other.ends, b))
    }
}

pub(super) fn perimeter(
    indices: &[usize],
    current: &[DVec2],
    prior: Option<&[DVec2]>,
) -> Result<()> {
    let mut edges = Vec::with_capacity(indices.len());
    for (i, &id) in indices.iter().enumerate() {
        let next = indices[(i + 1) % indices.len()];
        let ends = [id, next].map(|k| Motion::new(k, current, prior));
        let [a, b] = ends;
        let lo = a.start.min(b.start).min(a.at(1.)).min(b.at(1.));
        let hi = a.start.max(b.start).max(a.at(1.)).max(b.at(1.));
        edges.push(Edge { ends, lo, hi });
    }
    for (i, edge) in edges.iter().enumerate() {
        let end = edges.len() - usize::from(i == 0);
        for other in edges.iter().take(end).skip(i + 2) {
            ensure!(
                !edge.overlaps(other, prior.is_some()),
                "surface perimeter overlaps itself"
            );
        }
    }
    Ok(())
}

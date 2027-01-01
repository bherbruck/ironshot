//! Inward normal chord sampling on a verified, oriented material boundary.
use super::{
    DVec3, Face, GeometryError, InspectionOptions, Invalid, Mesh, TriangleTree, Vec3, example,
    predicates,
};
use robust::{Coord, orient2d};

/// Sampling distances use the same units as the mesh positions.
#[derive(Debug, Clone, Copy)]
pub struct WallOptions {
    /// Flag chords strictly shorter than this positive length.
    pub min_wall: f64,
    /// Split each triangle into congruent cells of at most this edge length.
    /// Without a spacing, use four cells per triangle.
    pub max_spacing: Option<f64>,
    /// Abort rather than omit faces when the requested sampling is too dense.
    pub max_samples: usize,
}

impl WallOptions {
    pub fn new(min_wall: f64) -> Self {
        Self {
            min_wall,
            max_spacing: None,
            max_samples: 4_000_000,
        }
    }

    pub(super) fn validate(self) -> Result<(), GeometryError> {
        if !(self.min_wall > 0. && self.min_wall.is_finite()) {
            return Err(Invalid(
                "minimum wall thickness must be positive and finite",
            ));
        }
        if self.max_spacing.is_some_and(|s| !s.is_finite() || s <= 0.) {
            return Err(Invalid("wall sample spacing must be positive and finite"));
        }
        Ok(())
    }

    fn divisions(self, [a, b, c]: [DVec3; 3]) -> usize {
        let Some(spacing) = self.max_spacing else {
            return 2;
        };
        let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
        (longest / spacing).ceil().max(1.) as usize
    }
}

/// One segment of solid material, from an interior point of a source
/// triangle to the first boundary encountered along its inward normal.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "cli", derive(serde::Serialize))]
pub struct WallSample {
    pub triangle: usize,
    pub opposite_triangle: usize,
    pub point: [f64; 3],
    pub opposite_point: [f64; 3],
    pub thickness: f64,
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "cli", derive(serde::Serialize))]
pub struct WallInspection {
    pub min_wall: f64,
    pub max_spacing: Option<f64>,
    pub samples: usize,
    /// Candidate ray-triangle tests after pruning by bounds.
    pub ray_checks: usize,
    pub minimum: Option<WallSample>,
    pub thin_samples: usize,
    /// Source triangles with at least one short chord.
    pub thin_triangles: usize,
    /// Sum of thin cell surface areas. Both sides of a wall may contribute.
    pub thin_area_estimate: f64,
    /// Missing or geometrically inconsistent exits fail the check.
    pub unresolved_samples: usize,
    /// Shortest sample on each of the first affected triangles.
    pub examples: Vec<WallSample>,
    /// Source triangle indices with at least one unresolved sample.
    pub unresolved_examples: Vec<usize>,
}

impl WallInspection {
    /// True if every probe returned a chord at least as long as requested.
    pub fn passes(&self) -> bool {
        self.samples > 0 && self.unresolved_samples == 0 && self.thin_samples == 0
    }
}

// Keep the ray origin relative to a triangle vertex while testing candidates.
// This avoids losing the sampling offset on parts far from the world origin.
struct Probe {
    anchor: DVec3,
    offset: DVec3,
    dir: DVec3,
    axis: usize,
}

#[derive(Clone, Copy)]
struct Hit {
    triangle: usize,
    distance: f64,
    exiting: bool,
}

impl Probe {
    fn local(&self, p: DVec3) -> DVec3 {
        (p - self.anchor) - self.offset
    }

    fn entry(&self, lo: Vec3, hi: Vec3) -> f64 {
        let lo = self.local(lo.as_dvec3());
        let hi = self.local(hi.as_dvec3());
        let mut enter = 0_f64;
        let mut exit = f64::INFINITY;
        for k in 0..3 {
            if self.dir[k] == 0. {
                if lo[k] > 0. || hi[k] < 0. {
                    return f64::INFINITY;
                }
                continue;
            }
            let t0 = lo[k] / self.dir[k];
            let t1 = hi[k] / self.dir[k];
            enter = enter.max(t0.min(t1));
            exit = exit.min(t0.max(t1));
        }
        // Inflate only the broad phase, by a few f64 ulps. The triangle test
        // below uses shared edge predicates without a geometric tolerance.
        let near = enter * (1. - 8. * f64::EPSILON);
        if near <= exit { near } else { f64::INFINITY }
    }

    // Shear into a coordinate system where the ray is the major axis.
    // Adjacent triangles use identical projected vertices; exact edge signs
    // include shared boundaries from both sides, even for grazing rays.
    fn hit(&self, triangle: usize, positions: [DVec3; 3]) -> Option<Hit> {
        let k = self.axis;
        let i = (k + 1) % 3;
        let j = (k + 2) % 3;
        let local = positions.map(|p| self.local(p));
        let [a, b, c] = local.map(|p| Coord {
            x: p[i] - p[k] * (self.dir[i] / self.dir[k]),
            y: p[j] - p[k] * (self.dir[j] / self.dir[k]),
        });
        let edge = |p, q| orient2d(p, q, Coord { x: 0., y: 0. });
        let w = [edge(b, c), edge(c, a), edge(a, b)];
        if w.iter().any(|&v| v < 0.) && w.iter().any(|&v| v > 0.) {
            return None;
        }
        let det = w.iter().sum::<f64>();
        if det == 0. {
            return None;
        }
        let [a, b, c] = local.map(|p| p[k]);
        // The scalar triple product avoids cancellation in interpolated
        // depths on thin, slanted facets. Keep a constant depth exact.
        let depth = if a == b && b == c {
            a
        } else {
            predicates::side(local, DVec3::ZERO) / det
        };
        let distance = depth / self.dir[k];
        (distance > 0. && distance.is_finite()).then_some(Hit {
            triangle,
            distance,
            exiting: det.signum() == self.dir[k].signum(),
        })
    }
}

struct Search<'a> {
    mesh: &'a Mesh,
    faces: &'a [Face],
    tree: &'a TriangleTree,
    nodes_left: usize,
    checks_left: usize,
}

impl Search<'_> {
    fn chord(&mut self, source: usize, probe: &Probe) -> Result<Option<WallSample>, GeometryError> {
        let mut nearest = None::<Hit>;
        self.tree.first_hit(
            &mut self.nodes_left,
            |lo, hi| probe.entry(lo, hi),
            |i| {
                if i == source {
                    return Ok(nearest.map_or(f64::INFINITY, |h| h.distance));
                }
                self.checks_left = self
                    .checks_left
                    .checked_sub(1)
                    .ok_or(Invalid("wall ray test budget exceeded"))?;
                let face = &self.faces[i];
                if let Some(hit) = probe.hit(face.source, face.precise(self.mesh))
                    && nearest.is_none_or(|p| {
                        (hit.distance, !hit.exiting, hit.triangle)
                            < (p.distance, !p.exiting, p.triangle)
                    })
                {
                    nearest = Some(hit);
                }
                Ok(nearest.map_or(f64::INFINITY, |h| h.distance))
            },
        )?;
        // A ray launched inside the material must exit before entering
        // another shell. Never silently measure across a gap or void.
        Ok(nearest.filter(|h| h.exiting).map(|hit| {
            let p = probe.anchor + probe.offset;
            WallSample {
                triangle: self.faces[source].source,
                opposite_triangle: hit.triangle,
                point: p.to_array(),
                opposite_point: (p + hit.distance * probe.dir).to_array(),
                thickness: hit.distance,
            }
        }))
    }
}

// A barycentric grid of order n yields exactly n² congruent subtriangles.
// Their centroids stay strictly off the source edges and have equal weight.
fn offsets(n: usize, u: DVec3, v: DVec3) -> impl Iterator<Item = DVec3> {
    (0..n).flat_map(move |i| {
        (0..n - i).flat_map(move |j| {
            let count = if i + j + 1 < n { 2 } else { 1 };
            (1..=count).map(move |d| {
                let r = d as f64 / 3.;
                (u * (i as f64 + r) + v * (j as f64 + r)) / n as f64
            })
        })
    })
}

pub(super) fn sample(
    mesh: &Mesh,
    faces: &[Face],
    tree: &TriangleTree,
    opt: InspectionOptions,
    settings: WallOptions,
) -> Result<WallInspection, GeometryError> {
    let mut report = WallInspection {
        min_wall: settings.min_wall,
        max_spacing: settings.max_spacing,
        ..Default::default()
    };
    for f in faces {
        let n = settings.divisions(f.precise(mesh));
        report.samples = n
            .checked_mul(n)
            .and_then(|k| k.checked_add(report.samples))
            .filter(|&k| k <= settings.max_samples)
            .ok_or(Invalid("wall sample budget exceeded"))?;
    }
    let mut search = Search {
        mesh,
        faces,
        tree,
        nodes_left: opt
            .max_pair_checks
            .saturating_add(report.samples)
            .saturating_mul(16),
        checks_left: opt.max_pair_checks,
    };
    for (i, face) in faces.iter().enumerate() {
        let t @ [a, b, c] = face.precise(mesh);
        let dir = -predicates::normal(t).normalize();
        let n = settings.divisions(t);
        let axis = dir.abs().max_position();
        let mut shortest = None::<WallSample>;
        let mut thin = 0usize;
        let mut unresolved = false;
        for offset in offsets(n, b - a, c - a) {
            let probe = Probe {
                anchor: a,
                offset,
                dir,
                axis,
            };
            let Some(s) = search.chord(i, &probe)? else {
                report.unresolved_samples += 1;
                unresolved = true;
                continue;
            };
            if shortest.is_none_or(|best| s.thickness < best.thickness) {
                shortest = Some(s);
            }
            thin += usize::from(s.thickness < settings.min_wall);
        }
        if unresolved {
            example(&mut report.unresolved_examples, face.source, opt);
        }
        if let Some(s) = shortest {
            if report.minimum.is_none_or(|m| s.thickness < m.thickness) {
                report.minimum = Some(s);
            }
            if thin > 0 {
                report.thin_triangles += 1;
                report.thin_samples += thin;
                report.thin_area_estimate += face.area * (thin as f64 / (n * n) as f64);
                example(&mut report.examples, s, opt);
            }
        }
    }
    report.ray_checks = opt.max_pair_checks - search.checks_left;
    Ok(report)
}

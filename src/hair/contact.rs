use super::{Guide, HairError, Root, Vec3};
use distance::Segment;

mod broad;
mod distance;
#[cfg(test)]
mod tests;

/// Hard contacts between guide segments. Enable with [super::Groom::contacts].
/// Taper is interpolated linearly along each simulation segment.
#[derive(Debug, Clone, Copy)]
pub struct FiberContacts {
    /// Also collide non-neighbouring sections of the same curve.
    pub self_collision: bool,
    /// Additional separation between surfaces in metres.
    pub gap: f32,
    /// Coulomb limit on tangential vs normal contact corrections.
    pub friction: f32,
    /// Maximum narrow-phase pairs per sweep. A budget overflow aborts
    /// the entire animation step and restores the previous pose and motion.
    pub max_pairs: usize,
}

impl Default for FiberContacts {
    fn default() -> Self {
        Self {
            self_collision: true,
            gap: 0.,
            friction: 0.3,
            max_pairs: 262_144,
        }
    }
}

impl FiberContacts {
    pub(super) fn valid(self) -> bool {
        self.max_pairs > 0
            && self.gap.is_finite()
            && self.gap >= 0.
            && self.friction.is_finite()
            && self.friction >= 0.
    }
}

/// Total work over all substeps and solver sweeps of one animation step.
#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct ContactStats {
    pub box_tests: u64,
    pub candidate_pairs: u64,
    /// Number of pair projections, including repeated constraint sweeps.
    pub corrections: u64,
    /// Projections using the incoming side of a swept contact.
    pub swept: u64,
    /// Largest incoming overlap before a projection, in metres.
    pub max_penetration: f32,
}

#[derive(Debug, Clone, Copy)]
struct Span {
    guide: usize,
    index: usize,
    arc: f32,
    length: f32,
}

impl Span {
    fn segment(self, guides: &[Guide]) -> Segment {
        let path = &guides[self.guide];
        let indices = [self.index, self.index + 1];
        Segment {
            old: indices.map(|i| path.particles[i].previous.as_dvec3()),
            now: indices.map(|i| path.points[i].position.as_dvec3()),
            radius: indices.map(|i| f64::from(path.points[i].radius)),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Workspace {
    pub roots: Vec<Root>,
    backup: Vec<(Vec3, Vec3)>,
    tree: broad::Tree,
}

// Checkpoints need only persistent state. All scratch data is overwritten
// from the current pose at the beginning of every step.
impl Clone for Workspace {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl Workspace {
    pub fn save(&mut self, guides: &[Guide], backup: bool) {
        self.roots.clear();
        self.roots.extend(guides.iter().map(|g| g.root));
        if backup {
            self.backup.clear();
            for path in guides {
                self.backup.extend(
                    path.points
                        .iter()
                        .zip(&path.particles)
                        .map(|(p, s)| (p.position, s.velocity)),
                );
            }
        }
    }

    pub fn restore(&self, guides: &mut [Guide]) {
        let mut previous = self.backup.iter();
        for (guide, &root) in guides.iter_mut().zip(&self.roots) {
            guide.root = root;
            for (point, state) in guide.points.iter_mut().zip(&mut guide.particles) {
                (point.position, state.velocity) =
                    *previous.next().expect("unchanged guide topology");
            }
        }
    }

    pub fn build(&mut self, guides: &[Guide]) -> Result<(), HairError> {
        self.tree.build(guides)
    }

    pub fn project(
        &mut self,
        guides: &mut [Guide],
        options: FiberContacts,
        stats: &mut ContactStats,
    ) -> Result<(), HairError> {
        self.tree.visit(guides, options, stats)
    }
}

fn project(
    guides: &mut [Guide],
    first: Span,
    second: Span,
    options: FiberContacts,
    stats: &mut ContactStats,
) {
    let a = first.segment(guides);
    let b = second.segment(guides);
    let Some((hit, normal, depth, swept)) = distance::movable_impact(
        &a,
        &b,
        options.gap.into(),
        first.index == 0 && second.index == 0,
    ) else {
        return;
    };
    let endpoints = [
        (first.guide, first.index, 1. - hit.a),
        (first.guide, first.index + 1, hit.a),
        (second.guide, second.index, hit.b - 1.),
        (second.guide, second.index + 1, -hit.b),
    ];
    // Unit point masses. Weight both the effective inverse mass and the
    // correction by the barycentric Jacobian. Kinematic roots have zero
    // inverse mass but their motion contributes to friction.
    let mut inverse_mass = 0.;
    let old = hit.separation(a.old, b.old);
    let mut reference = old;
    for (guide, i, w) in endpoints {
        if i > 0 {
            inverse_mass += w * w;
            reference += guides[guide].particles[i].repair.as_dvec3() * w;
        }
    }
    if inverse_mass < 1e-12 {
        return;
    }
    let motion = hit.separation(a.now, b.now) - old;
    let tangent = motion.reject_from_normalized(normal);
    let friction = tangent.clamp_length_max(depth * f64::from(options.friction));
    let impulse = (normal * depth - friction) / inverse_mass;
    // A collision close to a pin has little leverage. Limit the displacement
    // per sweep to avoid flinging a whole segment across the attachment.
    let cap = 0.5 * f64::from(first.length.min(second.length));
    let scale = (cap / impulse.length()).min(1.);
    // Repairing a pre-existing overlap must not create separating velocity.
    // Accumulate only the part of the correction still missing at t = 0.
    let bias = (hit.radius - normal.dot(reference)).clamp(0., depth);
    for (guide, i, w) in endpoints {
        if i > 0 {
            let weight = w * scale;
            guides[guide].points[i].position += (impulse * weight).as_vec3();
            guides[guide].particles[i].repair +=
                (normal * (bias * weight / inverse_mass)).as_vec3();
        }
    }
    stats.corrections += 1;
    stats.swept += u64::from(swept);
    stats.max_penetration = stats.max_penetration.max(depth as f32);
}

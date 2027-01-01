use super::{Groom, Guide, HairError};

/// Unilateral XPBD ties between matching rest arc lengths. Guides may have
/// different sampling densities. Each free point on the first guide gets
/// one tie to a linearly interpolated sample of the second guide.
#[derive(Clone, Copy, Debug)]
pub struct Clump {
    pub guides: [usize; 2],
    /// Fraction of the original separation removed at the tip, in [0, 1].
    /// The effect fades quadratically towards the roots.
    pub strength: f32,
    /// Mass-normalized compliance in s². Zero makes a hard tether.
    pub compliance: f32,
}

#[derive(Clone, Debug)]
struct Tie {
    span: usize,
    fraction: f32,
    reach: f32,
    radius: f32,
    lambda: f32,
}

#[derive(Clone, Debug)]
pub(super) struct Bundle {
    spec: Clump,
    ties: Vec<Tie>,
}

fn arc(path: &Guide) -> Vec<f64> {
    let mut length = 0.;
    path.particles
        .iter()
        .map(|p| {
            length += f64::from(p.length);
            length
        })
        .collect()
}

impl Groom {
    /// Link two guides without changing either rest curve. A pair can be
    /// registered once. Multiple different pairs can form a larger lock.
    pub fn add_clump(&mut self, spec: Clump) -> Result<(), HairError> {
        let [a, b] = spec.guides;
        if a == b
            || a >= self.guides.len()
            || b >= self.guides.len()
            || !(0.0..=1.).contains(&spec.strength)
            || !spec.compliance.is_finite()
            || spec.compliance < 0.
            || self
                .clumps
                .iter()
                .any(|c| c.spec.guides == [a, b] || c.spec.guides == [b, a])
        {
            return Err(HairError::Clump);
        }
        let (first, second) = (&self.guides[a], &self.guides[b]);
        let (left, right) = (arc(first), arc(second));
        let mut ties = Vec::with_capacity(left.len() - 1);
        let mut span = 0;
        for i in 1..left.len() {
            let t = left[i] / left[left.len() - 1];
            let distance = t * right[right.len() - 1];
            while span + 2 < right.len() && right[span + 1] < distance {
                span += 1;
            }
            let fraction = ((distance - right[span]) / (right[span + 1] - right[span])) as f32;
            let target = second.particles[span]
                .rest
                .lerp(second.particles[span + 1].rest, fraction);
            let separation = first.particles[i].rest.distance(target);
            let radius = first.points[i].radius
                + second.points[span].radius * (1. - fraction)
                + second.points[span + 1].radius * fraction;
            let reach = (separation * (1. - spec.strength * (t * t) as f32)).max(radius);
            if !reach.is_finite() || !fraction.is_finite() {
                return Err(HairError::Clump);
            }
            ties.push(Tie {
                span,
                fraction,
                reach,
                radius,
                lambda: 0.,
            });
        }
        self.clumps.push(Bundle { spec, ties });
        Ok(())
    }

    /// Remove only the inter-guide tethers, preserving motion and contacts.
    pub fn clear_clumps(&mut self) {
        self.clumps.clear();
    }
}

impl Bundle {
    pub fn reset(&mut self) {
        for tie in &mut self.ties {
            tie.lambda = 0.;
        }
    }

    pub fn project(&mut self, guides: &mut [Guide], dt2: f32, gap: f32) {
        let [a, b] = self.spec.guides;
        let alpha = self.spec.compliance / dt2;
        if !alpha.is_finite() {
            return;
        }
        for (index, tie) in self.ties.iter_mut().enumerate() {
            let i = index + 1;
            let j = tie.span;
            let t = tie.fraction;
            let s = if j == 0 { 0. } else { 1. - t };
            let target = guides[b].points[j]
                .position
                .lerp(guides[b].points[j + 1].position, t);
            let delta = guides[a].points[i].position - target;
            let distance = delta.length();
            if distance <= f32::MIN_POSITIVE {
                tie.lambda = 0.;
                continue;
            }
            // Do not make a tight lock fight a user-specified contact gap.
            let reach = tie.reach.max(tie.radius + gap);
            let change = (reach - distance - alpha * tie.lambda) / (1. + s * s + t * t + alpha);
            let next = (tie.lambda + change).min(0.);
            let impulse = delta * ((next - tie.lambda) / distance);
            tie.lambda = next;
            guides[a].points[i].position += impulse;
            guides[b].points[j].position -= s * impulse;
            guides[b].points[j + 1].position -= t * impulse;
        }
    }
}

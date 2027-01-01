//! A linear-size, stackless BVH over swept segment bounds. Each unordered
//! pair is visited once. The layout depends only on the current substep.
use super::{ContactStats, FiberContacts, Guide, HairError, Span, Vec3};

#[derive(Clone, Copy, Debug)]
struct Bounds {
    lo: Vec3,
    hi: Vec3,
}

impl Bounds {
    fn span(guides: &[Guide], span: Span) -> Self {
        let guide = &guides[span.guide];
        let end = |i: usize| {
            let point = guide.points[i];
            let old = guide.particles[i].previous;
            Self {
                lo: old.min(point.position) - Vec3::splat(point.radius),
                hi: old.max(point.position) + Vec3::splat(point.radius),
            }
        };
        end(span.index).union(end(span.index + 1))
    }

    fn union(self, other: Self) -> Self {
        Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.hi.cmpge(other.lo).all() && self.lo.cmple(other.hi).all()
    }
}

#[derive(Debug)]
struct Node {
    bounds: Bounds,
    span: Option<usize>,
    // First node outside this subtree, also the right sibling for left children.
    skip: usize,
}

#[derive(Debug, Default)]
pub(super) struct Tree {
    spans: Vec<Span>,
    bounds: Vec<Bounds>,
    order: Vec<usize>,
    nodes: Vec<Node>,
}

impl Tree {
    pub fn build(&mut self, guides: &[Guide]) -> Result<(), HairError> {
        self.spans.clear();
        self.bounds.clear();
        self.order.clear();
        self.nodes.clear();
        for (guide, path) in guides.iter().enumerate() {
            let mut arc = 0.;
            for index in 0..path.points.len() - 1 {
                let length = path.particles[index + 1].length;
                let span = Span {
                    guide,
                    index,
                    arc,
                    length,
                };
                let bounds = Bounds::span(guides, span);
                if !bounds.lo.is_finite() || !bounds.hi.is_finite() {
                    return Err(HairError::Diverged);
                }
                self.order.push(self.spans.len());
                self.spans.push(span);
                self.bounds.push(bounds);
                arc += length;
            }
        }
        build(&mut self.nodes, &self.bounds, &mut self.order);
        Ok(())
    }

    pub fn visit(
        &mut self,
        guides: &mut [Guide],
        options: FiberContacts,
        stats: &mut ContactStats,
    ) -> Result<(), HairError> {
        for (bounds, &span) in self.bounds.iter_mut().zip(&self.spans) {
            *bounds = Bounds::span(guides, span);
        }
        for i in (0..self.nodes.len()).rev() {
            self.nodes[i].bounds = match self.nodes[i].span {
                Some(id) => self.bounds[id],
                None => {
                    let left = &self.nodes[i + 1];
                    left.bounds.union(self.nodes[left.skip].bounds)
                }
            };
        }
        let mut budget = options.max_pairs;
        // Bound work even if degenerate overlapping subtrees contain
        // many excluded neighbours or self collision is disabled.
        let mut visits = self
            .spans
            .len()
            .saturating_mul(96)
            .saturating_add(budget.saturating_mul(16));
        for (i, &first) in self.spans.iter().enumerate() {
            let mut query = self.bounds[i];
            query.lo -= Vec3::splat(options.gap);
            query.hi += Vec3::splat(options.gap);
            let mut cursor = 0;
            while let Some(node) = self.nodes.get(cursor) {
                visits = visits.checked_sub(1).ok_or(HairError::ContactBudget)?;
                stats.box_tests += 1;
                if !query.overlaps(node.bounds) {
                    cursor = node.skip;
                    continue;
                }
                cursor += 1;
                let Some(j) = node.span else { continue };
                if j <= i {
                    continue;
                }
                let other = self.spans[j];
                if first.guide == other.guide {
                    if !options.self_collision || other.index <= first.index + 1 {
                        continue;
                    }
                    // A thick curved tube overlaps itself locally by design.
                    // Only test spans separated along the rest centreline.
                    let path = &guides[first.guide].points;
                    let gap = path[first.index + 1].radius + path[other.index].radius + options.gap;
                    if other.arc - (first.arc + first.length) <= gap {
                        continue;
                    }
                }
                budget = budget.checked_sub(1).ok_or(HairError::ContactBudget)?;
                stats.candidate_pairs += 1;
                super::project(guides, first, other, options, stats);
            }
        }
        Ok(())
    }
}

fn build(nodes: &mut Vec<Node>, bounds: &[Bounds], order: &mut [usize]) {
    let id = nodes.len();
    let first = order[0];
    let extent = order[1..]
        .iter()
        .fold(bounds[first], |a, &i| a.union(bounds[i]));
    nodes.push(Node {
        bounds: extent,
        span: (order.len() == 1).then_some(first),
        skip: id + 1,
    });
    if order.len() > 1 {
        let axis = (extent.hi - extent.lo).max_position();
        let center = |id: usize| 0.5 * bounds[id].lo[axis] + 0.5 * bounds[id].hi[axis];
        let mid = order.len() / 2;
        order.select_nth_unstable_by(mid, |&a, &b| {
            center(a).total_cmp(&center(b)).then(a.cmp(&b))
        });
        let (left, right) = order.split_at_mut(mid);
        build(nodes, bounds, left);
        build(nodes, bounds, right);
        nodes[id].skip = nodes.len();
    }
}

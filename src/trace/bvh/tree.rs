//! Flat hierarchy with adjacent children and a twelve-bin surface area
//! heuristic adapted from Bloodshot's linux/trace/bvh.c. Both levels
//! share this builder and near-first traversal.

use super::{Hit, Ray};
use glam::Vec3;
#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub(super) lo: Vec3,
    pub(super) hi: Vec3,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            lo: Vec3::splat(f32::INFINITY),
            hi: Vec3::splat(f32::NEG_INFINITY),
        }
    }
}

impl Bounds {
    fn merge(&mut self, other: Self) {
        self.lo = self.lo.min(other.lo);
        self.hi = self.hi.max(other.hi);
    }
    fn centroid_sum(self) -> Vec3 {
        self.lo + self.hi
    }
    pub(super) fn padded(self) -> Self {
        let pad = (self.lo.abs().max(self.hi.abs()) * (8.0 * f32::EPSILON)).max(Vec3::splat(1e-7));
        Self {
            lo: self.lo - pad,
            hi: self.hi + pad,
        }
    }
    fn cost(self, count: usize) -> f32 {
        let d = (self.hi - self.lo).max(Vec3::ZERO);
        (d.x * d.y + d.x * d.z + d.y * d.z) * count as f32
    }
    pub(super) fn entry(self, ray: &Ray, near: f32, far: f32) -> Option<f32> {
        let a = (self.lo - ray.origin) * ray.inverse;
        let b = (self.hi - ray.origin) * ray.inverse;
        let start = a.min(b).max_element().max(near);
        let end = a.max(b).min_element().min(far);
        (start <= end).then_some(start)
    }
}

#[derive(Default, Clone, Copy)]
struct Bin {
    bounds: Bounds,
    count: usize,
}

#[derive(Default, Clone, Copy)]
struct Node {
    bounds: Bounds,
    first: usize,
    // Zero denotes two children at first, first+1; otherwise a primitive range.
    count: usize,
}

const BINS: usize = 12;
const MAX_DEPTH: usize = 48;

fn partition<T>(
    boxes: &mut [Bounds],
    items: &mut [T],
    bounds: Bounds,
    centers: Bounds,
) -> Option<usize> {
    let n = boxes.len();
    let mut best = f32::INFINITY;
    let mut split = None;
    let scale = Vec3::splat(BINS as f32) / (centers.hi - centers.lo);
    let bin = |b: Bounds, axis: usize| {
        let x = (b.centroid_sum()[axis] - centers.lo[axis]) * scale[axis];
        (x as usize).min(BINS - 1)
    };
    for axis in 0..3 {
        if !scale[axis].is_finite() {
            continue;
        }
        let mut bins = [Bin::default(); BINS];
        for &b in boxes.iter() {
            let slot = &mut bins[bin(b, axis)];
            slot.bounds.merge(b);
            slot.count += 1;
        }
        let mut costs = [0.0; BINS];
        let mut left = Bin::default();
        for i in 0..BINS - 1 {
            left.bounds.merge(bins[i].bounds);
            left.count += bins[i].count;
            costs[i] = left.bounds.cost(left.count);
        }
        let mut right = Bin::default();
        for i in (1..BINS).rev() {
            right.bounds.merge(bins[i].bounds);
            right.count += bins[i].count;
            let cost = costs[i - 1] + right.bounds.cost(right.count);
            if right.count > 0 && right.count < n && cost < best {
                best = cost;
                split = Some((axis, i));
            }
        }
    }
    if n <= 12 && best >= bounds.cost(n - 1) {
        return None;
    }
    let mut mid = 0;
    if let Some((axis, cut)) = split {
        for i in 0..n {
            if bin(boxes[i], axis) < cut {
                boxes.swap(i, mid);
                items.swap(i, mid);
                mid += 1;
            }
        }
    }
    Some(if mid == 0 || mid == n { n / 2 } else { mid })
}

fn build<T>(
    nodes: &mut Vec<Node>,
    index: usize,
    boxes: &mut [Bounds],
    items: &mut [T],
    first: usize,
    depth: usize,
) {
    let mut bounds = Bounds::default();
    let mut centers = Bounds::default();
    for &b in boxes.iter() {
        bounds.merge(b);
        let p = b.centroid_sum();
        centers.merge(Bounds { lo: p, hi: p });
    }
    nodes[index] = Node {
        bounds: bounds.padded(),
        first,
        count: boxes.len(),
    };
    if boxes.len() <= 4 || depth == MAX_DEPTH {
        return;
    }
    let Some(mid) = partition(boxes, items, bounds, centers) else {
        return;
    };
    let next = nodes.len();
    nodes[index].first = next;
    nodes[index].count = 0;
    nodes.extend([Node::default(); 2]);
    build(
        nodes,
        next,
        &mut boxes[..mid],
        &mut items[..mid],
        first,
        depth + 1,
    );
    build(
        nodes,
        next + 1,
        &mut boxes[mid..],
        &mut items[mid..],
        first + mid,
        depth + 1,
    );
}

#[derive(Clone, Default)]
pub(super) struct Tree<T> {
    nodes: Vec<Node>,
    pub(super) items: Vec<T>,
}

impl<T> Tree<T> {
    pub(super) fn new(mut items: Vec<T>, mut boxes: Vec<Bounds>) -> Self {
        debug_assert_eq!(items.len(), boxes.len());
        let mut nodes = Vec::new();
        if !items.is_empty() {
            nodes.push(Node::default());
            build(&mut nodes, 0, &mut boxes, &mut items, 0, 0);
        }
        Self { nodes, items }
    }

    pub(super) fn bounds(&self) -> Option<Bounds> {
        self.nodes.first().map(|node| node.bounds)
    }

    /// Children follow their parent in storage, so reverse iteration
    /// updates every ancestor exactly once, with no stack or scratch space.
    pub(super) fn refit(&mut self, bounds_of: impl Fn(&T) -> Bounds) {
        for i in (0..self.nodes.len()).rev() {
            let Node { first, count, .. } = self.nodes[i];
            let mut bounds = Bounds::default();
            if count == 0 {
                bounds.merge(self.nodes[first].bounds);
                bounds.merge(self.nodes[first + 1].bounds);
            } else {
                for item in &self.items[first..first + count] {
                    bounds.merge(bounds_of(item));
                }
                bounds = bounds.padded();
            }
            self.nodes[i].bounds = bounds;
        }
    }
    /// Visit the nearer child first; shadow rays can stop at any blocker.
    pub(super) fn intersect(
        &self,
        ray: &Ray,
        min: f32,
        mut max: f32,
        shadow: bool,
        mut test: impl FnMut(&T, f32) -> Option<Hit>,
    ) -> Option<Hit> {
        self.nodes.first()?.bounds.entry(ray, min, max)?;
        let mut stack = [(0usize, 0.0); MAX_DEPTH + 1];
        let mut len = 1;
        let mut result: Option<Hit> = None;
        while len > 0 {
            len -= 1;
            let (i, start) = stack[len];
            if start > max {
                continue;
            }
            let node = self.nodes[i];
            let j = node.first;
            if node.count != 0 {
                for item in &self.items[j..j + node.count] {
                    if let Some(hit) = test(item, max) {
                        if shadow {
                            return Some(hit);
                        }
                        // Include exact ties so a refit and a fresh build always
                        // choose the same primitive along shared edges.
                        if result.as_ref().is_some_and(|old| {
                            old.distance == hit.distance
                                && (old.instance, old.face) <= (hit.instance, hit.face)
                        }) {
                            continue;
                        }
                        max = hit.distance.next_up();
                        result = Some(hit);
                    }
                }
            } else {
                let left = self.nodes[j].bounds.entry(ray, min, max);
                let right = self.nodes[j + 1].bounds.entry(ray, min, max);
                match (left, right) {
                    (Some(a), Some(b)) => {
                        let pair = if a < b {
                            [(j + 1, b), (j, a)]
                        } else {
                            [(j, a), (j + 1, b)]
                        };
                        stack[len..len + 2].copy_from_slice(&pair);
                        len += 2;
                    }
                    (Some(a), None) => {
                        stack[len] = (j, a);
                        len += 1;
                    }
                    (None, Some(b)) => {
                        stack[len] = (j + 1, b);
                        len += 1;
                    }
                    (None, None) => {}
                }
            }
        }
        result
    }
}

impl<T> Tree<T> {
    pub(super) fn near(&self, point: Vec3, radius: f32, mut visit: impl FnMut(&T)) {
        if self.nodes.is_empty() {
            return;
        }
        let mut stack = [0; MAX_DEPTH + 1];
        let mut len = 1;
        while len > 0 {
            len -= 1;
            let node = self.nodes[stack[len]];
            if point
                .clamp(node.bounds.lo, node.bounds.hi)
                .distance_squared(point)
                > radius * radius
            {
                continue;
            }
            if node.count == 0 {
                stack[len] = node.first;
                stack[len + 1] = node.first + 1;
                len += 2;
            } else {
                self.items[node.first..node.first + node.count]
                    .iter()
                    .for_each(&mut visit);
            }
        }
    }
}

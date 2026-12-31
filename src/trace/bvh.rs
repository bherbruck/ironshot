//! World-space acceleration with the twelve-bin surface area heuristic
//! from linux/trace/bvh.c. Child nodes are adjacent in a flat vector.

use crate::Scene;
use glam::{Mat3, Vec3};

pub(super) struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
    inverse: Vec3,
}

impl Ray {
    pub fn new(origin: Vec3, direction: Vec3) -> Self {
        // Keep products finite on slab boundaries for axis-aligned rays.
        let inverse = direction
            .recip()
            .clamp(Vec3::splat(-1e30), Vec3::splat(1e30));
        Self {
            origin,
            direction,
            inverse,
        }
    }
}

struct Triangle {
    vertex: Vec3,
    ab: Vec3,
    ac: Vec3,
    instance: usize,
    face: usize,
}

pub(super) struct Hit {
    pub distance: f32,
    pub instance: usize,
    pub face: usize,
    pub weights: Vec3,
    pub normal: Vec3,
}

impl Triangle {
    fn intersect(&self, ray: &Ray, min: f32, max: f32) -> Option<Hit> {
        let p = ray.direction.cross(self.ac);
        let inv = self.ab.dot(p).recip();
        let t = ray.origin - self.vertex;
        let u = t.dot(p) * inv;
        if !(0.0..=1.0).contains(&u) {
            return None;
        }
        let q = t.cross(self.ab);
        let v = ray.direction.dot(q) * inv;
        if v < 0.0 || u + v > 1.0 {
            return None;
        }
        let distance = self.ac.dot(q) * inv;
        if !(min..max).contains(&distance) {
            return None;
        }
        let normal = self.ab.cross(self.ac).normalize() * inv.signum();
        Some(Hit {
            distance,
            instance: self.instance,
            face: self.face,
            weights: Vec3::new(1.0 - u - v, u, v),
            normal,
        })
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    lo: Vec3,
    hi: Vec3,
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
    fn padded(self) -> Self {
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
    fn entry(self, ray: &Ray, near: f32, far: f32) -> Option<f32> {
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
    // Zero denotes two children at first, first+1; otherwise a triangle range.
    count: usize,
}

const BINS: usize = 12;
const MAX_DEPTH: usize = 48;

fn partition(
    boxes: &mut [Bounds],
    triangles: &mut [Triangle],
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
                triangles.swap(i, mid);
                mid += 1;
            }
        }
    }
    Some(if mid == 0 || mid == n { n / 2 } else { mid })
}

fn build(
    nodes: &mut Vec<Node>,
    index: usize,
    boxes: &mut [Bounds],
    triangles: &mut [Triangle],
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
    let Some(mid) = partition(boxes, triangles, bounds, centers) else {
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
        &mut triangles[..mid],
        first,
        depth + 1,
    );
    build(
        nodes,
        next + 1,
        &mut boxes[mid..],
        &mut triangles[mid..],
        first + mid,
        depth + 1,
    );
}

pub(super) struct Bvh {
    triangles: Vec<Triangle>,
    nodes: Vec<Node>,
    normal_transforms: Vec<Mat3>,
}

impl Bvh {
    pub fn new(scene: &Scene) -> Self {
        let mut triangles = Vec::new();
        let mut boxes = Vec::new();
        let mut normal_transforms = vec![Mat3::IDENTITY; scene.instances.len()];
        for (instance, item) in scene
            .instances
            .iter()
            .enumerate()
            .filter(|(_, i)| i.visible)
        {
            let linear = Mat3::from_mat4(item.transform);
            if linear.determinant() == 0.0 {
                continue;
            }
            normal_transforms[instance] = linear.inverse().transpose();
            let vertices: Vec<_> = item
                .mesh
                .positions()
                .iter()
                .map(|&p| item.transform.transform_point3(p))
                .collect();
            for (face, indices) in item.mesh.indices().iter().enumerate() {
                let [a, b, c] = indices.map(|i| vertices[i as usize]);
                if !(b - a).cross(c - a).length_squared().is_normal() {
                    continue;
                }
                triangles.push(Triangle {
                    vertex: a,
                    ab: b - a,
                    ac: c - a,
                    instance,
                    face,
                });
                boxes.push(Bounds {
                    lo: a.min(b).min(c),
                    hi: a.max(b).max(c),
                });
            }
        }
        let mut nodes = Vec::new();
        if !triangles.is_empty() {
            nodes.push(Node::default());
            build(&mut nodes, 0, &mut boxes, &mut triangles, 0, 0);
        }
        Self {
            nodes,
            triangles,
            normal_transforms,
        }
    }

    pub fn smooth_normal(&self, scene: &Scene, hit: &Hit, view: Vec3) -> Vec3 {
        let mesh = &scene.instances[hit.instance].mesh;
        let Some(normals) = mesh.normals() else {
            return hit.normal;
        };
        let [a, b, c] = mesh.indices()[hit.face].map(|i| normals[i as usize]);
        let w = hit.weights;
        let n = (self.normal_transforms[hit.instance] * (a * w.x + b * w.y + c * w.z))
            .normalize_or_zero();
        let n = if n.dot(hit.normal) < 0.0 { -n } else { n };
        if n.dot(view) > 0.0 { n } else { hit.normal }
    }

    /// Visit the nearer child first; shadow rays can stop at any blocker.
    pub fn intersect(&self, ray: &Ray, min: f32, mut max: f32, shadow: bool) -> Option<Hit> {
        self.nodes.first()?.bounds.entry(ray, min, max)?;
        let mut stack = [(0usize, 0.0); MAX_DEPTH + 1];
        let mut len = 1;
        let mut result = None;
        while len > 0 {
            len -= 1;
            let (i, start) = stack[len];
            if start > max {
                continue;
            }
            let node = self.nodes[i];
            let j = node.first;
            if node.count != 0 {
                for tri in &self.triangles[j..j + node.count] {
                    if let Some(hit) = tri.intersect(ray, min, max) {
                        if shadow {
                            return Some(hit);
                        }
                        max = hit.distance;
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

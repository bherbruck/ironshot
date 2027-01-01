//! Narrow phase adapted from Bloodshot's collide_shapes and collide_obb.
//! Normals point from B to A, so a positive impulse separates the pair.
use super::{Body, Shape};
use glam::{Mat3, Vec3};

#[derive(Clone, Copy, Debug)]
pub(super) struct Contact {
    pub a: usize,
    pub b: usize,
    pub point: Vec3,
    pub normal: Vec3,
    pub depth: f32,
}

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub index: usize,
    pub min: Vec3,
    pub max: Vec3,
}

impl Bounds {
    pub fn new(index: usize, body: Body) -> Self {
        let extent = match body.shape {
            Shape::Convex(_) | Shape::Mesh(_) => {
                unreachable!("solid bounds use transformed vertices")
            }
            Shape::Sphere { radius } => Vec3::splat(radius),
            Shape::Box { half } => Mat3::from_quat(body.rotation).abs() * half,
        };
        Self {
            index,
            min: body.position - extent,
            max: body.position + extent,
        }
    }
}

#[derive(Clone, Copy)]
struct BoxPose {
    center: Vec3,
    axes: [Vec3; 3],
    half: Vec3,
}

impl BoxPose {
    fn new(body: Body, half: Vec3) -> Self {
        let m = Mat3::from_quat(body.rotation);
        Self {
            center: body.position,
            axes: [m.x_axis, m.y_axis, m.z_axis],
            half,
        }
    }

    fn radius(self, axis: Vec3) -> f32 {
        self.axes
            .iter()
            .enumerate()
            .map(|(i, x)| x.dot(axis).abs() * self.half[i])
            .sum()
    }

    fn face(self, dir: Vec3) -> [Vec3; 4] {
        let mut i = 0;
        for j in 1..3 {
            if dir.dot(self.axes[j]).abs() > dir.dot(self.axes[i]).abs() {
                i = j;
            }
        }
        let center = self.center + self.axes[i] * (self.half[i] * dir.dot(self.axes[i]).signum());
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        let u = self.axes[j] * self.half[j];
        let v = self.axes[k] * self.half[k];
        [
            center - u - v,
            center + u - v,
            center + u + v,
            center - u + v,
        ]
    }

    fn edge(self, dir: Vec3, i: usize) -> (Vec3, Vec3) {
        let mut center = self.center;
        for j in 0..3 {
            if i != j {
                center += self.axes[j] * (self.half[j] * dir.dot(self.axes[j]).signum());
            }
        }
        (center, self.axes[i])
    }
}

pub(super) fn floor(a: usize, b: usize, body: Body, y: f32, out: &mut Vec<Contact>) {
    let mut add = |p: Vec3| {
        if p.y <= y {
            out.push(Contact {
                a,
                b,
                normal: Vec3::Y,
                point: p,
                depth: y - p.y,
            });
        }
    };
    match body.shape {
        Shape::Convex(_) | Shape::Mesh(_) => unreachable!("solid floor uses transformed vertices"),
        Shape::Sphere { radius } => add(body.position - Vec3::Y * radius),
        Shape::Box { half } => {
            let box_pose = BoxPose::new(body, half);
            for p in box_pose.face(Vec3::NEG_Y) {
                add(p);
            }
        }
    }
}

pub(super) fn pair(a: usize, b: usize, states: &[Body], out: &mut Vec<Contact>) {
    let (first, second) = (states[a], states[b]);
    let mut emit = |point: Vec3, normal: Vec3, depth: f32| {
        out.push(Contact {
            a,
            b,
            point,
            normal,
            depth,
        });
    };
    match (first.shape, second.shape) {
        (Shape::Convex(_) | Shape::Mesh(_), _) | (_, Shape::Convex(_) | Shape::Mesh(_)) => {
            unreachable!("mesh pairs use convex::pair")
        }
        (Shape::Sphere { radius: r }, Shape::Sphere { radius: s }) => {
            let delta = first.position - second.position;
            let distance = delta.length();
            if distance > r + s {
                return;
            }
            let n = delta.try_normalize().unwrap_or(Vec3::Y);
            let penetration = r + s - distance;
            emit(first.position - n * (r - 0.5 * penetration), n, penetration);
        }
        (Shape::Sphere { radius }, Shape::Box { half }) => {
            if let Some((p, n, d)) = sphere_box(first.position, radius, second, half) {
                emit(p, n, d);
            }
        }
        (Shape::Box { half }, Shape::Sphere { radius }) => {
            if let Some((p, n, d)) = sphere_box(second.position, radius, first, half) {
                emit(p, -n, d);
            }
        }
        (Shape::Box { half: x }, Shape::Box { half: y }) => {
            boxes(BoxPose::new(first, x), BoxPose::new(second, y), emit);
        }
    }
}

fn sphere_box(center: Vec3, radius: f32, body: Body, half: Vec3) -> Option<(Vec3, Vec3, f32)> {
    let p = body.rotation.conjugate() * (center - body.position);
    let q = p.clamp(-half, half);
    let delta = p - q;
    let (normal, depth) = if let Some(n) = delta.try_normalize() {
        (n, radius - delta.length())
    } else {
        // The center is inside. Choose the closest face for depenetration.
        let gap = half - p.abs();
        let i = gap.min_position();
        let mut n = Vec3::ZERO;
        n[i] = p[i].signum();
        (n, radius + gap[i])
    };
    let n = body.rotation * normal;
    (depth >= 0.).then_some((center - n * (radius - depth * 0.5), n, depth))
}

#[derive(Clone, Copy)]
enum Feature {
    FaceA(usize),
    FaceB(usize),
    Edges(usize, usize),
}

// Fifteen separating axes. Prefer a face over a nearly tied cross axis
// so resting stacks retain a contact polygon through small rotations.
fn boxes(a: BoxPose, b: BoxPose, mut emit: impl FnMut(Vec3, Vec3, f32)) {
    let delta = a.center - b.center;
    let mut best = f32::INFINITY;
    let mut normal = Vec3::ZERO;
    let mut feature = Feature::FaceA(0);
    let mut test = |axis: Vec3, candidate: Feature| {
        let signed = delta.dot(axis);
        let overlap = a.radius(axis) + b.radius(axis) - signed.abs();
        if overlap < 0. {
            return false;
        }
        let bias = if matches!(candidate, Feature::Edges(..)) {
            1.002
        } else {
            1.
        };
        if overlap * bias < best {
            best = overlap;
            normal = if signed < 0. { -axis } else { axis };
            feature = candidate;
        }
        true
    };
    for i in 0..3 {
        if !test(a.axes[i], Feature::FaceA(i)) || !test(b.axes[i], Feature::FaceB(i)) {
            return;
        }
    }
    for (i, u) in a.axes.iter().enumerate() {
        for (j, v) in b.axes.iter().enumerate() {
            let axis = u.cross(*v);
            if axis.length_squared() > 1e-10 && !test(axis.normalize(), Feature::Edges(i, j)) {
                return;
            }
        }
    }
    let (reference, incident, axis, dir) = match feature {
        Feature::FaceA(i) => (a, b, i, -normal),
        Feature::FaceB(i) => (b, a, i, normal),
        Feature::Edges(i, j) => {
            let (p, u) = a.edge(-normal, i);
            let (q, v) = b.edge(normal, j);
            // Minimize distance along the supporting segments, clamping both ends.
            let w = q - p;
            let dot = u.dot(v);
            let s = ((w.dot(u) - dot * w.dot(v)) / (1. - dot * dot).max(f32::EPSILON))
                .clamp(-a.half[i], a.half[i]);
            let t = (dot * s - w.dot(v)).clamp(-b.half[j], b.half[j]);
            let s = (w.dot(u) + dot * t).clamp(-a.half[i], a.half[i]);
            emit((p + s * u + q + t * v) * 0.5, normal, best);
            return;
        }
    };
    // Sutherland-Hodgman against the four side planes of the reference
    // face. Clipping a quad by four planes yields at most eight points.
    let mut polygon = [Vec3::ZERO; 8];
    polygon[..4].copy_from_slice(&incident.face(-dir));
    let mut count = 4;
    for i in 0..3 {
        if i == axis {
            continue;
        }
        for sign in [-1., 1.] {
            count = clip(
                &mut polygon,
                count,
                reference.center,
                reference.axes[i] * sign,
                reference.half[i],
            );
            if count == 0 {
                return;
            }
        }
    }
    for &p in &polygon[..count] {
        let depth = reference.half[axis] - dir.dot(p - reference.center);
        if depth >= 0. {
            emit(p + dir * (depth * 0.5), normal, depth);
        }
    }
}

fn clip(poly: &mut [Vec3; 8], count: usize, center: Vec3, normal: Vec3, limit: f32) -> usize {
    let input = *poly;
    let distance = |p: Vec3| (p - center).dot(normal) - limit;
    let mut prev = input[count - 1];
    let mut previous = distance(prev);
    let mut used = 0;
    for &p in &input[..count] {
        let current = distance(p);
        if (current < 0. && previous > 0.) || (current > 0. && previous < 0.) {
            poly[used] = prev.lerp(p, previous / (previous - current));
            used += 1;
        }
        if current <= 0. {
            poly[used] = p;
            used += 1;
        }
        prev = p;
        previous = current;
    }
    used
}

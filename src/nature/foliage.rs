//! Cambered blade strips and three-needle pine fascicles.
use super::{Random, TreeNode, TreeSpec, TreeSpecies::*};
use crate::{Mesh, geometry::GeometryError};
use glam::{Quat, Vec2, Vec3};
use std::f32::consts::TAU;

#[derive(Clone, Debug)]
pub(super) struct Leaf {
    end: usize,
    fraction: f32,
    axis: Vec3,
    up: Vec3,
    size: f32,
    phase: f32,
    tint: usize,
}

pub(super) fn attach(spec: TreeSpec, nodes: &[TreeNode]) -> Result<Vec<Leaf>, GeometryError> {
    let mut random = Random(spec.seed ^ 0x40c6_9242);
    let mut leaves = Vec::new();
    if spec.leaves == 0 {
        return Ok(leaves);
    }
    let twig = nodes.iter().map(|n| n.radius).fold(f32::INFINITY, f32::min);
    let whorl = match spec.species {
        Maple => 2,
        Pine => 3,
        _ => 1,
    };
    for (end, node) in nodes.iter().enumerate().skip(1) {
        if node.radius > twig * 1.85 || end <= 2 {
            continue;
        }
        let parent = nodes[node.parent.unwrap()].position;
        let tangent = (node.position - parent).normalize();
        let side = tangent.any_orthonormal_vector();
        let angle = TAU * random.unit();
        let step = if spec.species == Maple {
            TAU * 0.25
        } else {
            2.3999631
        };
        let count = usize::from(spec.leaves);
        for j in 0..count {
            let fraction = (j as f32 + random.range(0.18, 0.94)) / count as f32;
            for k in 0..whorl {
                let phase = angle + step * j as f32 + TAU * k as f32 / whorl as f32;
                let out = Quat::from_axis_angle(tangent, phase) * side;
                let inclination = if spec.species == Willow {
                    -0.88
                } else {
                    random.range(-0.42, 0.28)
                };
                let axis =
                    (out + tangent * random.range(0.4, 1.32) + Vec3::Y * inclination).normalize();
                let up = (Vec3::Y + random.sphere() * 0.66)
                    .reject_from_normalized(axis)
                    .try_normalize()
                    .unwrap_or_else(|| axis.any_orthonormal_vector());
                let light = 0.33 * random.unit()
                    + 0.4 * node.position.y / spec.height
                    + 0.27 * node.position.with_y(0.).length() / spec.crown_radius;
                let tint = if light < 0.49 {
                    0
                } else if light < 0.73 {
                    1
                } else {
                    2
                };
                leaves.push(Leaf {
                    end,
                    fraction,
                    axis,
                    up,
                    size: spec.leaf_length * random.range(0.72, 1.31),
                    phase,
                    tint,
                });
                if leaves.len() > 160_000 {
                    return Err(GeometryError::TooLarge);
                }
            }
        }
    }
    Ok(leaves)
}

#[derive(Default)]
struct Blades {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    uv: Vec<Vec2>,
    faces: Vec<[u32; 3]>,
    labels: Vec<u32>,
}

impl Blades {
    fn vertex(&mut self, p: Vec3, n: Vec3, u: f32, v: f32) -> u32 {
        self.positions.push(p);
        self.normals.push(n);
        self.uv.push(Vec2::new(u, v));
        self.positions.len() as u32 - 1
    }

    fn needles(&mut self, origin: Vec3, f: Vec3, up: Vec3, size: f32) {
        for i in 0..3 {
            let n = Quat::from_axis_angle(f, i as f32 * TAU / 3.) * up;
            let edge = f.cross(n) * size * 0.029;
            let tip = origin + (f + n * 0.23) * size;
            let a = self.vertex(origin - edge, n, 0., 0.);
            let b = self.vertex(origin + edge, n, 1., 0.);
            let c = self.vertex(tip, n, 0.5, 1.);
            self.faces.push([a, b, c]);
        }
    }

    // Widths are half-widths in multiples of length. Separate side and
    // midrib vertices give a pitched section without a texture or alpha.
    fn blade(&mut self, origin: Vec3, f: Vec3, up: Vec3, size: f32, profile: &[(f32, f32)]) {
        let side = f.cross(up);
        let base = self.vertex(origin, up, 0.5, 0.);
        let mut previous = base;
        for &(v, w) in profile {
            let center = origin + size * (f * v + up * v * (0.35 - 0.56 * v));
            for j in [-1_f32, 0., 1.] {
                let n = up + f * (1.12 * v - 0.35) + side * (j * 0.38);
                let p = center + (side * j - up * (0.3 * j.abs())) * (w * size);
                self.vertex(p, n, j * 0.5 + 0.5, v);
            }
            let row = self.positions.len() as u32 - 3;
            if previous == base {
                self.faces
                    .extend([[base, row + 1, row], [base, row + 2, row + 1]]);
            } else {
                for k in 0..2 {
                    let a = previous + k;
                    let b = row + k;
                    self.faces.extend([[a, a + 1, b + 1], [a, b + 1, b]]);
                }
            }
            previous = row;
        }
        let tip = self.vertex(origin + (f - up * 0.21) * size, up + f * 0.77, 0.5, 1.);
        self.faces.extend([
            [previous, previous + 1, tip],
            [previous + 1, previous + 2, tip],
        ]);
    }

    fn finish(self) -> Result<Option<Mesh>, GeometryError> {
        if self.positions.is_empty() {
            return Ok(None);
        }
        Ok(Some(
            Mesh::new(self.positions, self.faces)?
                .with_uvs(self.uv)?
                .with_normals(self.normals)?
                .with_faces(self.labels)?,
        ))
    }
}

pub(super) fn mesh(
    spec: TreeSpec,
    leaves: &[Leaf],
    bind: &[TreeNode],
    nodes: &[Vec3],
    rotations: &[Quat],
    flutter: f32,
    strength: f32,
) -> Result<[Option<Mesh>; 3], GeometryError> {
    let profile: &[(f32, f32)] = match spec.species {
        Oak => &[
            (0.24, 0.23),
            (0.35, 0.14),
            (0.49, 0.29),
            (0.62, 0.17),
            (0.77, 0.23),
        ],
        Maple => &[
            (0.28, 0.31),
            (0.39, 0.21),
            (0.51, 0.47),
            (0.56, 0.145),
            (0.72, 0.14),
        ],
        Birch => &[(0.25, 0.26), (0.46, 0.31), (0.72, 0.17)],
        Willow => &[(0.3, 0.077), (0.6, 0.064)],
        Pine => &[],
    };
    let mut groups: [Blades; 3] = Default::default();
    for (id, l) in leaves.iter().enumerate() {
        let parent = bind[l.end].parent.unwrap();
        let pos = nodes[parent].lerp(nodes[l.end], l.fraction);
        let pitch = (strength * 0.06).min(0.84) * (flutter + l.phase).sin();
        let q = rotations[l.end] * Quat::from_axis_angle(l.axis.cross(l.up), pitch);
        let (axis, up) = (q * l.axis, q * l.up);
        let group = &mut groups[l.tint];
        if spec.species == Pine {
            group.needles(pos, axis, up, l.size);
        } else {
            group.blade(pos, axis, up, l.size, profile);
        }
        group.labels.resize(group.faces.len(), id as u32);
    }
    let [a, b, c] = groups;
    Ok([a.finish()?, b.finish()?, c.finish()?])
}

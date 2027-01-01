//! Species scaffolds, incremental nearest-attractor growth and branch radii.
use super::{Random, TreeNode, TreeSpec, TreeSpecies::*};
use crate::geometry::GeometryError;
use glam::Vec3;
use std::f32::consts::TAU;

const GOLDEN: f32 = 2.3999631;

fn push(nodes: &mut Vec<TreeNode>, parent: usize, position: Vec3) -> usize {
    let id = nodes.len();
    nodes.push(TreeNode {
        parent: Some(parent),
        position,
        radius: 0.,
    });
    id
}

fn radial(angle: f32) -> Vec3 {
    let (s, c) = angle.sin_cos();
    Vec3::new(c, 0., s)
}

fn scaffold(spec: TreeSpec, random: &mut Random) -> Vec<TreeNode> {
    let mut nodes = vec![TreeNode {
        parent: None,
        position: Vec3::ZERO,
        radius: 0.,
    }];
    let height = spec.height;
    let pine = spec.species == Pine;
    let bend = match spec.species {
        Pine => 0.002,
        Birch => 0.013,
        _ => 0.021,
    };
    let crown = height - spec.trunk_height;
    let angle = TAU * random.unit();
    // A short first span localizes the root flare.
    let mut parent = push(&mut nodes, 0, Vec3::Y * (spec.trunk_height * 0.22));
    let mut lateral = Vec3::ZERO;
    for k in 0..=12 {
        let t = k as f32 / 12.;
        lateral += bend * height * radial(random.unit() * TAU);
        let position =
            lateral + Vec3::Y * (spec.trunk_height + crown * t * if pine { 1. } else { 0.89 });
        parent = push(&mut nodes, parent, position);
        if k == 12 {
            break;
        }
        let arms = if pine {
            5
        } else if spec.species == Maple {
            2
        } else {
            1
        };
        for arm in 0..arms {
            let azimuth = angle
                + GOLDEN * k as f32
                + arm as f32 * TAU / (arms as f32)
                + random.range(-0.25, 0.25);
            let dir = radial(azimuth);
            let width = if pine {
                (1. - t).powf(0.85)
            } else {
                (1. - t * t).sqrt() * 0.7
            };
            let length = spec.crown_radius * width * random.range(0.64, 1.);
            let rise = if pine {
                0.
            } else {
                crown * (1. - t) * random.range(0.24, 0.57)
            };
            let mut last = parent;
            for j in 1..=5 {
                let u = j as f32 / 5.;
                let y = if pine {
                    length * (u * u * 0.34 - u * 0.29)
                } else {
                    rise * u * (1.23 - 0.23 * u)
                };
                let p = position
                    + dir * (u * length)
                    + Vec3::Y * y
                    + random.sphere() * length * (if pine { 0.025 } else { 0.09 });
                last = push(&mut nodes, last, p);
            }
        }
    }
    nodes
}

struct Site {
    position: Vec3,
    best: f32,
    node: usize,
}

fn colonize(
    spec: TreeSpec,
    nodes: &mut Vec<TreeNode>,
    random: &mut Random,
) -> Result<(), GeometryError> {
    let mut sites = Vec::with_capacity(spec.sites as usize);
    for _ in 0..spec.sites {
        let t = if spec.species == Pine {
            random.unit().powf(1.5)
        } else {
            random.range(0.04, 1.)
        };
        let width = match spec.species {
            Pine => (1. - t).powf(0.83),
            Willow => (1. - (1.45 * t - 0.5).powi(2)).sqrt(),
            _ => (4. * t * (1. - t)).sqrt(),
        };
        let y = if spec.species == Willow {
            0.37 + 0.63 * t
        } else {
            t
        };
        let position = radial(random.unit() * TAU)
            * (spec.crown_radius * width * random.unit().sqrt())
            + Vec3::Y * (spec.trunk_height + (spec.height - spec.trunk_height) * y);
        sites.push(Site {
            position,
            best: f32::INFINITY,
            node: 0,
        });
    }

    // Sites remember the closest point in all previous generations. Each
    // flush therefore only visits the new nodes, without a spatial index.
    let mut first = 2;
    let capture = (1.16 * spec.step).powi(2);
    let reach = (7. * spec.step).powi(2);
    for _ in 0..64 {
        let mut sums = vec![Vec3::ZERO; nodes.len()];
        sites.retain_mut(|site| {
            for (index, node) in nodes.iter().enumerate().skip(first) {
                let d2 = node.position.distance_squared(site.position);
                if d2 < site.best {
                    site.node = index;
                    site.best = d2;
                }
            }
            if site.best <= capture {
                return false;
            }
            if site.best < reach {
                sums[site.node] += (site.position - nodes[site.node].position).normalize();
            }
            true
        });
        first = nodes.len();
        for (i, sum) in sums.into_iter().enumerate() {
            let Some(aim) = sum.try_normalize() else {
                continue;
            };
            let current = nodes[i].position;
            let tangent = (current - nodes[nodes[i].parent.unwrap()].position).normalize();
            let jitter = if spec.species == Oak { 0.33 } else { 0.16 };
            let direction =
                (aim + tangent * 0.25 + Vec3::Y * 0.12 + random.sphere() * jitter).normalize();
            push(nodes, i, current + direction * spec.step);
        }
        if nodes.len() > 24_000 {
            return Err(GeometryError::TooLarge);
        }
        if nodes.len() == first {
            break;
        }
    }
    Ok(())
}

fn pendulous(spec: TreeSpec, nodes: &mut Vec<TreeNode>, random: &mut Random) {
    let mut terminal = vec![true; nodes.len()];
    for n in nodes.iter().skip(1) {
        terminal[n.parent.unwrap()] = false;
    }
    for (i, tip) in terminal.into_iter().enumerate() {
        if !tip {
            continue;
        }
        let origin = nodes[i].position;
        let dir = Vec3::new(origin.x, 0., origin.z).normalize_or_zero();
        let willow = spec.species == Willow;
        let fall = if willow {
            random.range(0.19, 0.52)
        } else {
            random.range(0.025, 0.10)
        };
        let fall = (spec.height * fall).min(origin.y * 0.88);
        let segments = if willow { 9 } else { 3 };
        let mut last = i;
        for j in 1..=segments {
            let t = j as f32 / segments as f32;
            let spread = (t * 2.3).sin() * 0.2;
            let p = origin + (dir * spread - Vec3::Y * t * t + random.sphere() * 0.014) * fall;
            last = push(nodes, last, p);
        }
    }
}

// Accumulate terminal flow in reverse topological order. The largest child
// continues the parent's tube. Side shoots start at a shared centerline node.
fn pipes(spec: TreeSpec, nodes: &mut [TreeNode]) -> Vec<Vec<usize>> {
    let mut flow = vec![0_f32; nodes.len()];
    let mut continuation: Vec<Option<usize>> = vec![None; nodes.len()];
    for i in (1..nodes.len()).rev() {
        let parent = nodes[i].parent.unwrap();
        flow[i] = flow[i].max(1.);
        flow[parent] += flow[i];
        if continuation[parent].is_none_or(|child| flow[child] < flow[i]) {
            continuation[parent] = Some(i);
        }
    }
    for (i, node) in nodes.iter_mut().enumerate() {
        node.radius = spec.radius * (flow[i] / flow[0]).powf(spec.pipe_exponent.recip());
        if i == 0 {
            node.radius *= 1.42;
        }
    }
    let mut paths = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        let mut path = match node.parent {
            None => vec![0],
            Some(parent) if continuation[parent] == Some(i) => continue,
            Some(parent) => vec![parent, i],
        };
        let mut current = i;
        while let Some(next) = continuation[current] {
            path.push(next);
            current = next;
        }
        paths.push(path);
    }
    paths
}

type Skeleton = (Vec<TreeNode>, Vec<Vec<usize>>);

pub(super) fn grow(spec: TreeSpec) -> Result<Skeleton, GeometryError> {
    let mut random = Random(spec.seed);
    let mut nodes = scaffold(spec, &mut random);
    colonize(spec, &mut nodes, &mut random)?;
    if matches!(spec.species, Willow | Birch) {
        pendulous(spec, &mut nodes, &mut random);
    }
    let paths = pipes(spec, &mut nodes);
    Ok((nodes, paths))
}

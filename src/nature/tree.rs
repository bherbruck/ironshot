use super::{
    foliage::{self, Leaf},
    growth, tubes,
};
use crate::{
    Instance, Material, Mesh,
    geometry::{GeometryError, StrandPoint},
};
use glam::{Quat, Vec3, vec3};
use std::time::Duration;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TreeSpecies {
    #[default]
    Oak,
    Maple,
    Pine,
    Birch,
    Willow,
}

/// Botanical dimensions are in metres. The target height and radius describe
/// the crown envelope. Individual twigs and blades may extend past it.
#[derive(Debug, Clone, Copy)]
pub struct TreeSpec {
    pub species: TreeSpecies,
    pub seed: u64,
    pub height: f32,
    /// Height of the first major fork.
    pub trunk_height: f32,
    pub crown_radius: f32,
    /// Attractor count for space colonization, in 1..=4096.
    pub sites: u16,
    /// Length of new internodes.
    pub step: f32,
    /// Mature trunk radius above the basal flare.
    pub radius: f32,
    /// Exponent in the branching law r^p = sum(child_r^p), in 1.5..=3.5.
    pub pipe_exponent: f32,
    pub leaf_length: f32,
    /// Blade groups per exposed internode, in 0..=16. Zero gives bare wood.
    pub leaves: u8,
}

impl Default for TreeSpec {
    fn default() -> Self {
        Self::new(TreeSpecies::Oak, 12., 1)
    }
}

impl TreeSpec {
    pub fn new(species: TreeSpecies, height: f32, seed: u64) -> Self {
        let (trunk, crown, radius, leaf, leaves) = match species {
            TreeSpecies::Oak => (0.25, 0.47, 0.027, 0.021, 6),
            TreeSpecies::Maple => (0.26, 0.39, 0.022, 0.021, 4),
            TreeSpecies::Pine => (0.11, 0.24, 0.018, 0.026, 7),
            TreeSpecies::Birch => (0.32, 0.26, 0.014, 0.016, 7),
            TreeSpecies::Willow => (0.21, 0.43, 0.027, 0.026, 6),
        };
        Self {
            seed,
            species,
            height,
            trunk_height: height * trunk,
            crown_radius: height * crown,
            radius: height * radius,
            sites: 720,
            step: height * 0.027,
            pipe_exponent: 2.3,
            leaf_length: height * leaf,
            leaves,
        }
    }

    /// Grow once, then reuse the skeleton and leaf attachments for each frame.
    pub fn grow(self) -> Result<Tree, GeometryError> {
        let h = self.height;
        if !(0.001..=10000.).contains(&h)
            || !(0.02..=0.9).contains(&(self.trunk_height / h))
            || !(0.03..=2.).contains(&(self.crown_radius / h))
            || !(0.0001..=0.1).contains(&(self.radius / h))
            || !(0.005..=0.2).contains(&(self.step / h))
            || !(0.00001..=0.3).contains(&(self.leaf_length / h))
            || !(1..=4096).contains(&self.sites)
            || self.leaves > 16
            || !(1.5..=3.5).contains(&self.pipe_exponent)
        {
            return Err(GeometryError::Invalid(
                "invalid tree proportions or density",
            ));
        }
        let (nodes, paths) = growth::grow(self)?;
        let leaves = foliage::attach(self, &nodes)?;
        Ok(Tree {
            spec: self,
            nodes,
            paths,
            leaves,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TreeNode {
    /// Parent index, always smaller than this node's index.
    pub parent: Option<usize>,
    pub position: Vec3,
    pub radius: f32,
}

#[derive(Debug, Clone)]
pub struct Tree {
    spec: TreeSpec,
    nodes: Vec<TreeNode>,
    paths: Vec<Vec<usize>>,
    leaves: Vec<Leaf>,
}

#[derive(Debug, Clone, Copy)]
pub struct TreeWind {
    /// Velocity vector in metres per second. Zero returns the bind pose.
    pub velocity: Vec3,
    /// Positive multiplier for wood stiffness.
    pub stiffness: f32,
    /// Quantize all oscillators to integer harmonics of this period.
    pub period: Option<Duration>,
}

impl Default for TreeWind {
    fn default() -> Self {
        Self {
            velocity: Vec3::X * 4.,
            stiffness: 1.,
            period: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TreePalette {
    pub bark: Material,
    /// Increasing lightness, from shaded foliage to fresh tips.
    pub foliage: [Material; 3],
}

impl TreePalette {
    pub fn new(bark: Vec3, foliage: [Vec3; 3]) -> Self {
        Self {
            bark: Material {
                albedo: bark,
                roughness: 0.88,
                ..Default::default()
            },
            foliage: foliage.map(|albedo| Material {
                albedo,
                roughness: 0.67,
                subsurface: 0.3,
                ..Default::default()
            }),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TreePose {
    pub nodes: Vec<Vec3>,
    pub bark: Mesh,
    /// Meshes by pigment group. Bare trees leave all three empty.
    pub foliage: [Option<Mesh>; 3],
}

impl TreePose {
    /// Bark first, then nonempty pigment groups in palette order.
    pub fn instances(self, palette: TreePalette) -> impl Iterator<Item = Instance> {
        std::iter::once(Instance::new(self.bark, palette.bark)).chain(
            self.foliage
                .into_iter()
                .zip(palette.foliage)
                .filter_map(|(m, p)| m.map(|mesh| Instance::new(mesh, p))),
        )
    }
}

impl Tree {
    pub fn nodes(&self) -> &[TreeNode] {
        &self.nodes
    }
    pub fn leaf_count(&self) -> usize {
        self.leaves.len()
    }
    pub fn palette(&self) -> TreePalette {
        let bark = if self.spec.species == TreeSpecies::Birch {
            vec3(0.59, 0.53, 0.46)
        } else {
            vec3(0.125, 0.059, 0.029)
        };
        let green = match self.spec.species {
            TreeSpecies::Pine => vec3(0.038, 0.18, 0.09),
            TreeSpecies::Willow => vec3(0.20, 0.36, 0.068),
            _ => vec3(0.11, 0.32, 0.035),
        };
        TreePalette::new(bark, [green * 0.42, green, green * vec3(1.95, 1.44, 1.1)])
    }

    /// Procedural three-band wind. Each segment rotates around its posed
    /// parent, so forks stay attached and lengths stay fixed. The topology
    /// is invariant across time samples for a given tree.
    pub fn pose(&self, time: Duration, wind: TreeWind) -> Result<TreePose, GeometryError> {
        let speed = wind.velocity.length();
        if !speed.is_finite()
            || !wind.stiffness.is_finite()
            || wind.stiffness <= 0.
            || wind.period == Some(Duration::ZERO)
        {
            return Err(GeometryError::Invalid("invalid tree wind"));
        }
        let phase = |hz: f64| {
            let cycles = match wind.period {
                Some(period) => {
                    let fraction =
                        (time.as_nanos() % period.as_nanos()) as f64 / period.as_nanos() as f64;
                    fraction * (hz * period.as_secs_f64()).round().max(1.)
                }
                None => time.as_secs_f64() * hz,
            };
            (cycles.fract() * std::f64::consts::TAU) as f32
        };
        let (slow, fast, flutter) = (phase(0.28), phase(1.37), phase(7.6));
        let flow = wind.velocity.normalize_or_zero();
        let strength = (speed / wind.stiffness).min(25.);
        let gust = strength * (0.65 + 0.37 * slow.sin() + 0.16 * (2. * slow).sin());
        let mut nodes = Vec::with_capacity(self.nodes.len());
        let mut rotations = Vec::with_capacity(self.nodes.len());
        for (i, node) in self.nodes.iter().enumerate() {
            let (p, q) = if let Some(parent) = node.parent.filter(|_| strength > 0.) {
                let span = node.position - self.nodes[parent].position;
                let height = node.position.y / self.spec.height;
                let phase = node.position.dot(vec3(4., 6., 1.)) / self.spec.height;
                let flex = (1. - node.radius / self.spec.radius).clamp(0., 1.).powi(3);
                let angle = gust * height * 0.014
                    + strength
                        * flex
                        * (0.016 * (fast + phase).sin() + 0.003 * (fast * 2. + i as f32).cos());
                let q = Quat::from_scaled_axis(span.normalize().cross(flow) * angle);
                (nodes[parent] + q * span, q)
            } else {
                (node.position, Quat::IDENTITY)
            };
            nodes.push(p);
            rotations.push(q);
        }
        let paths: Vec<_> = self
            .paths
            .iter()
            .map(|path| {
                path.iter()
                    .enumerate()
                    .map(|(j, &i)| {
                        let radius = if j == 0 && i != 0 {
                            self.nodes[path[1]].radius * 1.12
                        } else {
                            self.nodes[i].radius
                        };
                        StrandPoint {
                            position: nodes[i],
                            radius,
                        }
                    })
                    .collect()
            })
            .collect();
        let bark = tubes(&paths, 7, 2)?;
        let foliage = foliage::mesh(
            self.spec,
            &self.leaves,
            &self.nodes,
            &nodes,
            &rotations,
            flutter,
            strength,
        )?;
        Ok(TreePose {
            nodes,
            bark,
            foliage,
        })
    }
}

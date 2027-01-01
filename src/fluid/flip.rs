//! Liquid markers on a staggered grid. Each cell owns its three low faces.
//! A one-cell solid halo makes all six neighbour lookups branch-free.

mod pressure;
mod spray;
#[cfg(test)]
mod tests;

use super::{FluidError, Liquid, Particle};
use glam::{UVec3, Vec3};
use pressure::Pressure;

/// Pressure and particle transfer settings for [Liquid::flip_solver].
#[derive(Clone, Copy, Debug)]
pub struct Flip {
    /// Target grid width in marker spacings. Each axis fits the tank exactly.
    pub cell_width: f32,
    /// Zero gives fully dissipative PIC, one retains FLIP velocity increments.
    pub flip_ratio: f32,
    pub pressure_iterations: u16,
    /// Relative RMS divergence target for the conjugate gradient solve.
    pub tolerance: f32,
    /// Maximum secondary spray births per exposed marker per second.
    /// Set to zero to skip secondary particles entirely.
    pub spray_rate: f32,
    /// Minimum local speed variation in m/s to generate spray.
    pub spray_threshold: f32,
    pub max_spray: u32,
    pub seed: u32,
}

impl Default for Flip {
    fn default() -> Self {
        Self {
            cell_width: 2.,
            flip_ratio: 0.92,
            pressure_iterations: 64,
            tolerance: 1e-5,
            spray_rate: 0.,
            spray_threshold: 0.28,
            max_spray: 10000,
            seed: 1,
        }
    }
}

/// Measured on the grid just before and after the last projection.
/// Divergence is the root mean square in inverse seconds over wet cells.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProjectionStats {
    pub wet_cells: usize,
    pub iterations: u16,
    pub divergence_before: f32,
    pub divergence_after: f32,
    /// Sum of the volumes of cells containing one or more markers. This
    /// coarse envelope overestimates the volume of thin sheets and jets.
    pub occupied_volume: f64,
}

/// Secondary spray droplet, a visual tracer without independent liquid mass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spray {
    pub position: Vec3,
    pub velocity: Vec3,
    pub radius: f32,
    pub age: f32,
    pub lifetime: f32,
}

#[derive(Clone, Copy, Default)]
struct Node {
    solid: bool,
    blocked: [bool; 3],
    /// One-based pressure row. Zero means air or solid.
    row: usize,
    velocity: Vec3,
    previous: Vec3,
    weight: Vec3,
}

pub(super) struct Grid {
    options: Flip,
    size: UVec3,
    origin: Vec3,
    h: Vec3,
    stride: [usize; 3],
    nodes: Vec<Node>,
    wet: Vec<usize>,
    pressure: Pressure,
    random: u32,
    pub(super) stats: Option<ProjectionStats>,
    pub(super) spray: Vec<Spray>,
}

impl Grid {
    pub(super) fn new(liquid: &Liquid, options: Flip) -> Result<Self, FluidError> {
        if !(1.0..=8.).contains(&options.cell_width)
            || !(0.0..=1.).contains(&options.flip_ratio)
            || options.pressure_iterations == 0
            || !(1e-9..=0.1).contains(&options.tolerance)
            || [options.spray_rate, options.spray_threshold]
                .iter()
                .any(|x| !x.is_finite() || *x < 0.)
            || options.max_spray > 1_000_000
        {
            return Err(FluidError::Settings);
        }
        let extent = liquid.max - liquid.min;
        let resolution = (extent / (liquid.spacing * options.cell_width))
            .ceil()
            .max(Vec3::splat(2.));
        let h = extent / resolution;
        if !h.is_finite()
            || h.min_element() < 1e-6
            || (resolution + 2.).element_product() > 2_097_152.
        {
            return Err(FluidError::Settings);
        }
        let size = resolution.as_uvec3() + UVec3::splat(2);
        let stride = [1, size.x as usize, (size.x * size.y) as usize];
        let mut grid = Self {
            options,
            size,
            origin: liquid.min,
            h,
            stride,
            nodes: vec![
                Node {
                    solid: true,
                    ..Default::default()
                };
                size.element_product() as usize
            ],
            wet: Vec::new(),
            pressure: Pressure::default(),
            random: options.seed,
            stats: None,
            spray: Vec::new(),
        };
        let solid = |p| -> Result<bool, FluidError> {
            for shape in &liquid.obstacles {
                let d = shape.distance(p);
                if !d.is_finite() {
                    return Err(FluidError::NonFinite);
                }
                if d <= 0. {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        // Classify cell centres and faces separately to catch thin barriers
        // passing directly between two otherwise open cells.
        for z in 0..size.z {
            for y in 0..size.y {
                for x in 0..size.x {
                    let c = UVec3::new(x, y, z);
                    let i = grid.index(c);
                    let center = liquid.min + (c.as_vec3() - 0.5) * h;
                    let boundary = c.min_element() == 0 || (c + UVec3::ONE).cmpge(size).any();
                    grid.nodes[i].solid = boundary || solid(center)?;
                    for axis in 0..3 {
                        grid.nodes[i].blocked[axis] = grid.nodes[i].solid
                            || grid.nodes[i - stride[axis]].solid
                            || solid(center - 0.5 * h * Vec3::AXES[axis])?;
                    }
                }
            }
        }
        Ok(grid)
    }

    pub(super) fn reset(&mut self) {
        self.stats = None;
        self.random = self.options.seed;
        self.spray.clear();
    }

    fn index(&self, c: UVec3) -> usize {
        c.x as usize + c.y as usize * self.stride[1] + c.z as usize * self.stride[2]
    }

    fn cell(&self, p: Vec3) -> usize {
        self.index(
            ((p - self.origin) / self.h)
                .as_uvec3()
                .min(self.size - UVec3::splat(3))
                + UVec3::ONE,
        )
    }

    fn stencil(&self, p: Vec3, axis: usize) -> [(usize, f32); 8] {
        let v = (p - self.origin) / self.h + 0.5 + 0.5 * Vec3::AXES[axis];
        let base = v.as_uvec3().min(self.size - UVec3::splat(2));
        let start = self.index(base);
        let t = (v - base.as_vec3()).clamp(Vec3::ZERO, Vec3::ONE);
        let [_, dy, dz] = self.stride;
        std::array::from_fn(|i| {
            let x = i & 1;
            let y = (i >> 1) & 1;
            let z = i >> 2;
            let w = [1. - t.x, t.x][x] * [1. - t.y, t.y][y] * [1. - t.z, t.z][z];
            (start + x + dy * y + dz * z, w)
        })
    }

    fn scatter(&mut self, particles: &[Particle]) {
        self.wet.clear();
        for n in &mut self.nodes {
            n.row = 0;
            n.velocity = Vec3::ZERO;
            n.weight = Vec3::ZERO;
        }
        for p in particles {
            let i = self.cell(p.position);
            if self.nodes[i].solid {
                continue;
            }
            if self.nodes[i].row == 0 {
                self.wet.push(i);
                self.nodes[i].row = self.wet.len();
            }
            for axis in 0..3 {
                for (i, w) in self.stencil(p.position, axis) {
                    let node = &mut self.nodes[i];
                    node.weight[axis] += w;
                    node.velocity[axis] += w * p.velocity[axis];
                }
            }
        }
        // A marker exactly on a grid plane can leave its opposite face
        // without a sample. Extend the known component across the cell
        // before divergence is evaluated, preserving uniform translations.
        for &i in &self.wet {
            for (k, &d) in self.stride.iter().enumerate() {
                let j = i + d;
                let (empty, full) = if self.nodes[i].weight[k] < 1e-8 {
                    (i, j)
                } else if self.nodes[j].weight[k] < 1e-8 {
                    (j, i)
                } else {
                    continue;
                };
                self.nodes[empty].velocity[k] = self.nodes[full].velocity[k];
                self.nodes[empty].weight[k] = self.nodes[full].weight[k];
            }
        }
        for n in &mut self.nodes {
            n.previous = n.velocity / n.weight.max(Vec3::splat(1e-12));
            n.velocity = n.previous;
            for (axis, &blocked) in n.blocked.iter().enumerate() {
                if blocked {
                    n.velocity[axis] = 0.;
                }
            }
        }
    }

    fn gather(&self, p: Particle) -> (Vec3, Vec3) {
        if self.nodes[self.cell(p.position)].solid {
            return (p.velocity, p.velocity);
        }
        let mut pic = Vec3::ZERO;
        let mut delta = Vec3::ZERO;
        for axis in 0..3 {
            let mut weight = 0.;
            for (i, w) in self.stencil(p.position, axis) {
                let node = &self.nodes[i];
                // Never mix pressure-free air/air faces or solid tangents
                // into the liquid. Renormalise the truncated stencil.
                if node.row == 0
                    && (i < self.stride[axis] || self.nodes[i - self.stride[axis]].row == 0)
                {
                    continue;
                }
                weight += w;
                pic[axis] += w * node.velocity[axis];
                delta[axis] += w * (node.velocity[axis] - node.previous[axis]);
            }
            if weight > 1e-6 {
                pic[axis] /= weight;
                delta[axis] /= weight;
            } else {
                pic[axis] = p.velocity[axis];
                delta[axis] = 0.;
            }
        }
        (pic, p.velocity + delta)
    }

    pub(super) fn advance(
        &mut self,
        liquid: &Liquid,
        particles: &mut [Particle],
        dt: f32,
    ) -> Result<(), FluidError> {
        if particles.is_empty() {
            return Ok(());
        }
        self.scatter(particles);
        self.project()?;
        if self.options.spray_rate > 0. {
            self.advance_spray(liquid, dt);
        }
        for p in particles {
            let (pic, flip) = self.gather(*p);
            p.velocity = pic.lerp(flip, self.options.flip_ratio);
            if !p.velocity.is_finite() || !pic.is_finite() {
                return Err(FluidError::NonFinite);
            }
            if self.options.spray_rate > 0. {
                self.shed(*p, pic, liquid, dt);
            }
            // Advect using the projected grid velocity. Keep the FLIP
            // residual on the marker for the next particle-to-grid pass.
            p.position += pic * dt;
        }
        Ok(())
    }
}

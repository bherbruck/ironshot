//! Single-step, oxidizer-limited flame model with normalized concentrations.

use super::Solver;
use glam::Vec4;

/// Normalized one-step reaction. Concentrations and heat are scene parameters,
/// not calibrated gas measurements. A zero burn rate disables the reaction.
#[derive(Clone, Copy, Debug)]
pub struct Combustion {
    /// Available oxidizer in air entering the domain.
    pub ambient_oxidizer: f32,
    /// Minimum normalized temperature at which the reaction sustains itself.
    pub ignition: f32,
    /// First-order rate per second for the limiting reactant.
    pub burn_rate: f32,
    /// Oxidizer consumed per unit of fuel burned.
    pub oxidizer_per_fuel: f32,
    /// Heat and soot added per unit of fuel burned.
    pub heat_release: f32,
    pub soot_yield: f32,
    /// Volumetric expansion per unit of fuel burned.
    pub expansion: f32,
    /// Reactant diffusivity in squared world units per second.
    pub diffusivity: f32,
}

impl Default for Combustion {
    fn default() -> Self {
        Self {
            ambient_oxidizer: 1.0,
            ignition: 0.2,
            burn_rate: 10.0,
            oxidizer_per_fuel: 1.0,
            heat_release: 1.0,
            soot_yield: 1.25,
            expansion: 0.6,
            diffusivity: 0.0015,
        }
    }
}

impl Combustion {
    pub(super) fn valid(self) -> bool {
        self.oxidizer_per_fuel.is_finite()
            && self.oxidizer_per_fuel > 0.0
            && [
                self.ambient_oxidizer,
                self.ignition,
                self.burn_rate,
                self.heat_release,
                self.soot_yield,
                self.expansion,
                self.diffusivity,
            ]
            .into_iter()
            .all(|n| n.is_finite() && n >= 0.0)
    }

    // The fourth channel stores oxygen deficit. The zero-valued open
    // boundary therefore supplies fresh air during advection and diffusion.
    pub(super) fn react(&self, cell: &mut Vec4, fraction: f32) -> f32 {
        if cell.y < self.ignition || cell.z <= 0.0 {
            return 0.0;
        }
        let oxygen = (self.ambient_oxidizer - cell.w).max(0.0);
        let consumed = cell.z.min(oxygen / self.oxidizer_per_fuel) * fraction;
        cell.z -= consumed;
        cell.w = (cell.w + consumed * self.oxidizer_per_fuel).min(self.ambient_oxidizer);
        cell.y += consumed * self.heat_release;
        cell.x += consumed * self.soot_yield;
        consumed
    }
}

impl Solver<'_> {
    pub(super) fn burn(&mut self, dt: f32) {
        let reaction = self.config.combustion;
        // Explicit six-face diffusion, limited to the stability bound.
        let mix = (reaction.diffusivity * dt / self.grid.cell.powi(2)).min(1.0 / 6.0);
        if mix > 0.0 {
            let [x, y, z] = self.grid.strides;
            self.grid.each(|i, _| {
                if self.walls.solid[i] {
                    return;
                }
                let mut sum = Vec4::ZERO;
                for j in [i - x, i + x, i - y, i + y, i - z, i + z] {
                    if !self.walls.solid[j] {
                        sum += self.medium[j];
                    }
                }
                self.next_m[i] =
                    self.medium[i] * (1.0 - mix * self.walls.open[i] as f32) + sum * mix;
            });
            self.grid.each(|i, _| {
                self.medium[i].z = self.next_m[i].z;
                self.medium[i].w = self.next_m[i].w;
            });
        }
        let fraction = -(-reaction.burn_rate * dt).exp_m1();
        self.grid.each(|i, _| {
            let consumed = reaction.react(&mut self.medium[i], fraction);
            self.reaction[i] = consumed / dt;
            self.velocity[i].y += consumed * reaction.heat_release * self.config.buoyancy * dt;
        });
    }
}

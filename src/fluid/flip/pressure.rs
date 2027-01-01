//! Pressure impulse phi = dt * pressure / density. Solve -L phi = -div u
//! and subtract grad phi with precisely the same face mask and spacings.

use super::{FluidError, Grid, ProjectionStats};

#[derive(Default)]
pub(super) struct Pressure {
    rows: Vec<Row>,
    values: Vec<f64>,
    direction: Vec<f64>,
    product: Vec<f64>,
    residual: Vec<f64>,
}

/// Row zero is a sentinel with zero pressure. A face against air contributes
/// only to the diagonal. A solid face contributes nothing (zero normal flux).
#[derive(Default)]
struct Row {
    neighbors: [usize; 6],
    diagonal: f64,
    reciprocal: f64,
}

impl Pressure {
    fn reset(&mut self, n: usize) {
        self.rows.clear();
        self.rows.push(Row::default());
        for v in [
            &mut self.values,
            &mut self.direction,
            &mut self.product,
            &mut self.residual,
        ] {
            v.clear();
            v.resize(n + 1, 0.);
        }
    }

    /// Jacobi-preconditioned conjugate gradients. Start from zero for
    /// history-independent results, including completely enclosed regions
    /// where pressure itself is defined only up to an additive constant.
    fn solve(&mut self, weights: [f64; 3], limit: u16, tolerance: f32) -> u16 {
        let mut rz = 0.;
        let mut norm = 0.;
        for (i, row) in self.rows.iter().enumerate().skip(1) {
            let r = self.residual[i];
            norm += r * r;
            self.direction[i] = r * row.reciprocal;
            rz += r * self.direction[i];
        }
        let threshold = norm * f64::from(tolerance).powi(2);
        let mut iterations = 0;
        while iterations < limit && norm > threshold && rz > 0. {
            let mut curvature = 0.;
            for (i, row) in self.rows.iter().enumerate().skip(1) {
                let mut v = row.diagonal * self.direction[i];
                for (k, &w) in weights.iter().enumerate() {
                    v -= w
                        * (self.direction[row.neighbors[2 * k]]
                            + self.direction[row.neighbors[2 * k + 1]]);
                }
                self.product[i] = v;
                curvature += self.direction[i] * v;
            }
            if curvature <= rz * 1e-14 {
                break;
            }
            let alpha = rz / curvature;
            let mut next = 0.;
            norm = 0.;
            for (i, row) in self.rows.iter().enumerate().skip(1) {
                self.values[i] += alpha * self.direction[i];
                self.residual[i] -= alpha * self.product[i];
                let r = self.residual[i];
                next += r * r * row.reciprocal;
                norm += r * r;
            }
            let beta = next / rz;
            for (i, row) in self.rows.iter().enumerate().skip(1) {
                self.direction[i] = self.residual[i] * row.reciprocal + beta * self.direction[i];
            }
            rz = next;
            iterations += 1;
        }
        iterations
    }
}

impl Grid {
    fn divergence(&self, i: usize) -> f64 {
        self.stride
            .iter()
            .enumerate()
            .map(|(axis, &d)| {
                (f64::from(self.nodes[i + d].velocity[axis])
                    - f64::from(self.nodes[i].velocity[axis]))
                    / f64::from(self.h[axis])
            })
            .sum()
    }

    pub(super) fn project(&mut self) -> Result<(), FluidError> {
        let n = self.wet.len();
        let count = n.max(1) as f64;
        let weights = self.h.to_array().map(|v| 1. / f64::from(v).powi(2));
        self.pressure.reset(n);
        let mut before = 0.;
        for &i in &self.wet {
            let mut row = Row::default();
            let rhs = -self.divergence(i);
            before += rhs * rhs;
            self.pressure.residual[self.nodes[i].row] = rhs;
            for (k, &d) in self.stride.iter().enumerate() {
                for (side, face, other) in [(0, i, i - d), (1, i + d, i + d)] {
                    if !self.nodes[face].blocked[k] {
                        row.neighbors[2 * k + side] = self.nodes[other].row;
                        row.diagonal += weights[k];
                    }
                }
            }
            if row.diagonal > 0. {
                row.reciprocal = 1. / row.diagonal;
            }
            self.pressure.rows.push(row);
        }
        let iterations = self.pressure.solve(
            weights,
            self.options.pressure_iterations,
            self.options.tolerance,
        );
        // Visit each wet face once. Include positive free-surface faces
        // whose storage belongs to the adjacent air cell.
        for &i in &self.wet {
            for (k, &d) in self.stride.iter().enumerate() {
                let center = self.pressure.values[self.nodes[i].row];
                let dx = f64::from(self.h[k]);
                if !self.nodes[i].blocked[k] {
                    let lower = self.pressure.values[self.nodes[i - d].row];
                    self.nodes[i].velocity[k] -= ((center - lower) / dx) as f32;
                }
                if !self.nodes[i + d].blocked[k] && self.nodes[i + d].row == 0 {
                    self.nodes[i + d].velocity[k] += (center / dx) as f32;
                }
            }
        }
        let after = self
            .wet
            .iter()
            .map(|&i| self.divergence(i).powi(2))
            .sum::<f64>();
        if !(after + before).is_finite() {
            return Err(FluidError::NonFinite);
        }
        self.stats = Some(ProjectionStats {
            wet_cells: n,
            iterations,
            divergence_before: (before / count).sqrt() as f32,
            divergence_after: (after / count).sqrt() as f32,
            occupied_volume: n as f64 * self.h.as_dvec3().element_product(),
        });
        Ok(())
    }
}

//! First-order finite volumes. At a bed step both columns are reconstructed
//! over the higher bottom. Subtracting the local hydrostatic pressure in
//! each face flux preserves a level, motionless lake, even at a dry bank.
use super::{Cell, ShallowWater, Solver, WaterError};
use glam::{Vec2, Vec4, vec4};

fn state(c: Cell, depth: f32) -> Vec4 {
    let velocity = c.velocity();
    vec4(
        depth,
        depth * velocity.x,
        depth * velocity.y,
        depth * c.foam_fraction(),
    )
}

impl Solver<'_> {
    pub(super) fn stable_dt(&self) -> Result<f32, WaterError> {
        let s = self.spec;
        let mut speed = 0f32;
        for c in &self.cells {
            let v = c.velocity().abs().max_element() + (s.gravity * c.depth).sqrt();
            if !v.is_finite() {
                return Err(WaterError::Step);
            }
            speed = speed.max(v);
        }
        for d in &self.drops {
            speed = speed.max(d.velocity.x.abs()).max(d.velocity.z.abs());
        }
        let rate = (2. * speed + s.film.drift.abs().element_sum()) / s.spacing
            + 4. * s.film.diffusivity / (s.spacing * s.spacing);
        // Bound outgoing mass through four faces, the diffusion stencil,
        // and horizontal droplet displacement in the same substep.
        Ok(0.75 / rate.max(1e-8))
    }

    pub(super) fn flow(&mut self, dt: f32) -> Result<(), WaterError> {
        let s = self.spec;
        let w = s.width();
        let ratio = dt / s.spacing;
        self.delta.fill(Cell::default());
        for (i, &a) in self.cells.iter().enumerate() {
            for (stride, n, low, high) in [
                (1, Vec2::X, i % w == 0, i % w == w - 1),
                (w, Vec2::Y, i < w, i + w >= self.cells.len()),
            ] {
                // The reflected state has opposite normal velocity. Its
                // Rusanov mass flux is zero at either closed boundary.
                if low || high {
                    let v = a.velocity().dot(n);
                    let speed = v.abs() + (s.gravity * a.depth).sqrt();
                    let sign = if low { -1. } else { 1. };
                    self.delta[i].discharge -= ratio * a.depth * v * (speed + sign * v) * n;
                }
                if high {
                    continue;
                }
                let j = i + stride;
                let (left, right) = self.delta.split_at_mut(j);
                let da = &mut left[i];
                let db = &mut right[0];
                let b = self.cells[j];
                let step = (s.bottom(j) + b.film) - (s.bottom(i) + a.film);
                if a.depth > 0. || b.depth > 0. {
                    exchange(s, a, b, da, db, step, n, ratio);
                }

                // Conservative capillary diffusion and first-order upwind
                // film drainage. No transport through boundary faces.
                let wick = (a.absorbed - b.absorbed) * s.film.diffusivity * ratio / s.spacing;
                da.absorbed -= wick;
                db.absorbed += wick;
                let v = s.film.drift.dot(n);
                let drift = ratio * v * if v >= 0. { a.film } else { b.film };
                da.film -= drift;
                db.film += drift;
            }
        }

        let drag = (-s.drag * dt).exp();
        let decay = (-s.foam_decay * dt).exp();
        let f = s.film;
        let uptake = -(-f.absorption * dt).exp_m1();
        for (c, d) in self.cells.iter_mut().zip(&self.delta) {
            c.depth = (c.depth + d.depth).max(0.);
            c.discharge = (c.discharge + d.discharge) * drag;
            c.foam = ((c.foam + d.foam) * decay).clamp(0., c.depth);
            c.absorbed = (c.absorbed + d.absorbed).max(0.);
            c.film = (c.film + d.film).max(0.);
            let absorbed = ((c.depth + c.film) * uptake).min((f.capacity - c.absorbed).max(0.));
            c.absorbed += absorbed;
            let from_film = c.film.min(absorbed);
            c.film -= from_film;
            c.remove(absorbed - from_film);
            c.retain(f.retention);
            // A small, uniform evaporative flux dries the rim first.
            let evaporated = f.evaporation * dt;
            let surface = evaporated.min(c.film);
            c.film -= surface;
            c.absorbed = (c.absorbed - (evaporated - surface)).max(0.);
            if c.depth <= 1e-6 {
                c.discharge = Vec2::ZERO;
            }
            if !c.finite() {
                return Err(WaterError::Step);
            }
        }
        Ok(())
    }
}

impl Cell {
    pub(super) fn finite(self) -> bool {
        self.discharge.is_finite()
            && (self.depth + self.foam + self.film + self.absorbed).is_finite()
    }
    fn remove(&mut self, amount: f32) {
        if amount <= 0. {
            return;
        }
        let depth = (self.depth - amount).max(0.);
        let fraction = if self.depth > 0. {
            depth / self.depth
        } else {
            0.
        };
        self.depth = depth;
        self.discharge *= fraction;
        self.foam *= fraction;
    }
    pub(super) fn retain(&mut self, limit: f32) {
        if self.film > limit {
            self.depth += self.film - limit;
            self.film = limit;
        } else {
            let transfer = (limit - self.film).min(self.depth);
            self.film += transfer;
            self.remove(transfer);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn exchange(
    s: &ShallowWater,
    a: Cell,
    b: Cell,
    da: &mut Cell,
    db: &mut Cell,
    step: f32,
    n: Vec2,
    ratio: f32,
) {
    let ha = (a.depth - step.max(0.)).max(0.);
    let hb = (b.depth + step.min(0.)).max(0.);
    let ua = a.velocity().dot(n);
    let ub = b.velocity().dot(n);
    let speed = (ua.abs() + (s.gravity * ha).sqrt()).max(ub.abs() + (s.gravity * hb).sqrt());
    let flux = 0.5 * ratio * ((ua + speed) * state(a, ha) + (ub - speed) * state(b, hb));
    let momentum = Vec2::new(flux.y, flux.z);
    let force = (0.25 * s.gravity * ratio * (hb - ha) * (hb + ha)) * n;
    da.depth -= flux.x;
    db.depth += flux.x;
    da.discharge -= momentum + force;
    db.discharge += momentum - force;
    da.foam -= flux.w;
    db.foam += flux.w;
}

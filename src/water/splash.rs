use super::{Drop, Impact, Solver, WaterError};
use glam::{Vec2, Vec3, vec2, vec3};

impl Solver<'_> {
    pub(super) fn fire_events(&mut self) -> Result<(), WaterError> {
        while let Some(&(tick, impact)) = self.events.get(self.next) {
            if tick > self.tick {
                break;
            }
            self.next += 1;
            self.deposit(impact)?;
            if impact.spray > 0. {
                self.launch(impact)?;
            }
        }
        if self.cells.iter().any(|cell| !cell.finite()) {
            return Err(WaterError::Step);
        }
        Ok(())
    }

    fn surface_y(&self, p: Vec2) -> f32 {
        let s = self.spec;
        let a = (p - s.origin) / s.spacing;
        let x = (a.x as usize).min(s.width() - 1);
        let z = (a.y as usize).min(usize::from(s.cells[1]) - 1);
        let i = z * s.width() + x;
        s.bottom(i) + self.cells[i].film + self.cells[i].depth
    }

    // Renormalise a compact footprint even at a corner of the domain.
    // The tangential impulse skews the footprint into an elliptical skid.
    fn deposit(&mut self, impact: Impact) -> Result<(), WaterError> {
        let s = self.spec;
        let volume = impact.volume * (1. - impact.spray);
        if volume == 0. {
            return Ok(());
        }
        let normal = -impact.velocity.y;
        let tangent = vec2(impact.velocity.x, impact.velocity.z);
        let axis = tangent.try_normalize().unwrap_or(Vec2::X);
        let across = impact.radius.max(s.spacing * 1.1);
        let along = across * (1. + (tangent.length() / (normal + 0.5)).min(2.));
        let center = (impact.center - s.origin) / s.spacing;
        let radius = along / s.spacing;
        let low = (center - radius).floor().as_uvec2();
        let high = (center + radius).ceil().as_uvec2();
        let footprint = || {
            (low.y as usize..(high.y as usize).min(usize::from(s.cells[1])))
                .flat_map(move |z| {
                    (low.x as usize..(high.x as usize).min(s.width()))
                        .map(move |x| z * s.width() + x)
                })
                .filter_map(move |i| {
                    let p = s.point(i) - impact.center;
                    let d = (p.dot(axis) / along).powi(2) + (p.perp_dot(axis) / across).powi(2);
                    (d < 1.).then_some((i, (1. - d).powi(2), p))
                })
        };
        let weight = footprint().map(|(_, w, _)| w).sum::<f32>();
        let scale = volume / (weight * s.spacing * s.spacing);
        if !scale.is_finite() {
            return Err(WaterError::Step);
        }
        for (i, w, offset) in footprint() {
            let c = &mut self.cells[i];
            let depth = scale * w;
            let outward = offset.normalize_or_zero() * (0.48 * normal);
            c.depth += depth;
            c.discharge += (tangent + outward) * depth;
            c.foam = (c.foam + depth * normal * 0.5).min(c.depth);
            c.retain(s.film.retention);
        }
        Ok(())
    }

    fn launch(&mut self, impact: Impact) -> Result<(), WaterError> {
        let volume = impact.volume * impact.spray / f32::from(impact.droplets);
        let s = self.spec;
        let mut seed = impact.seed;
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / 16777216.
        };
        for k in 0..impact.droplets {
            let direction = Vec2::from_angle(
                (k as f32 + random()) * std::f32::consts::TAU / f32::from(impact.droplets),
            );
            let p = (impact.center + direction * impact.radius * (0.3 + 0.65 * random()))
                .clamp(s.origin, s.high());
            let speed = -impact.velocity.y;
            let lateral = direction * speed * (0.07 + 0.24 * random());
            let velocity = vec3(
                impact.velocity.x * 0.4 + lateral.x,
                speed * (0.17 + 0.37 * random()),
                impact.velocity.z * 0.4 + lateral.y,
            );
            let mut drop = Drop {
                volume,
                velocity,
                position: vec3(p.x, self.surface_y(p), p.y),
            };
            drop.position.y += drop.radius();
            if !drop.position.is_finite() || !velocity.is_finite() || volume <= 0. {
                return Err(WaterError::Step);
            }
            self.drops.push(drop);
        }
        Ok(())
    }

    pub(super) fn fly(&mut self, dt: f32) -> Result<(), WaterError> {
        let s = self.spec;
        let high = s.high();
        let mut i = 0;
        while i < self.drops.len() {
            let mut drop = self.drops[i];
            drop.position += dt * (drop.velocity - 0.5 * dt * s.gravity * Vec3::Y);
            drop.velocity.y -= dt * s.gravity;
            for (axis, lo, hi) in [(0, s.origin.x, high.x), (2, s.origin.y, high.y)] {
                if drop.position[axis] < lo || drop.position[axis] > hi {
                    drop.position[axis] = drop.position[axis].clamp(lo, hi);
                    drop.velocity[axis] *= -0.4;
                }
            }
            if !drop.position.is_finite() || !drop.velocity.is_finite() {
                return Err(WaterError::Step);
            }
            let p = vec2(drop.position.x, drop.position.z);
            if drop.position.y - drop.radius() <= self.surface_y(p) {
                self.drops.swap_remove(i);
                self.deposit(Impact {
                    center: p,
                    radius: 2. * drop.radius(),
                    volume: drop.volume,
                    velocity: drop.velocity.with_y(drop.velocity.y.min(0.)),
                    spray: 0.,
                    droplets: 0,
                    ..Default::default()
                })?;
            } else {
                self.drops[i] = drop;
                i += 1;
            }
        }
        Ok(())
    }
}

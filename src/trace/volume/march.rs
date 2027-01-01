//! Exact traversal of piecewise-constant fields. A cursor advances across
//! the next x, y or z plane. Paths merge the next plane of each intersected
//! grid so a source in one volume sees the attenuation of every other one.

use super::{Phase, PreparedScene, Ray, VolumeGrid, Voxel};
use crate::trace::{
    CameraSegment,
    dielectric::Media,
    sampling::{FIRST_BOUNCE, Sample},
};
use glam::{DVec3, Vec3};

struct Cursor<'a> {
    grid: &'a VolumeGrid,
    cell: [usize; 3],
    step: [isize; 3],
    next: DVec3,
    delta: DVec3,
    start: f64,
    exit: f64,
}

impl VolumeGrid {
    fn cursor(&self, ray: &Ray, min: f32, max: f32) -> Option<Cursor<'_>> {
        let mut start = f64::from(min);
        let mut exit = f64::from(max);
        let d = &self.domain;
        let origin = ray.origin.as_dvec3();
        let dir = ray.direction.as_dvec3();
        for axis in 0..3 {
            if dir[axis] == 0. {
                if origin[axis] < d.lower[axis] || origin[axis] >= d.upper[axis] {
                    return None;
                }
            } else {
                let a = (d.lower[axis] - origin[axis]) / dir[axis];
                let b = (d.upper[axis] - origin[axis]) / dir[axis];
                start = start.max(a.min(b));
                exit = exit.min(a.max(b));
            }
        }
        if start >= exit {
            return None;
        }
        let local = (origin - d.lower + start * dir) / d.spacing;
        let mut cell = [0; 3];
        let mut next = DVec3::splat(f64::INFINITY);
        let mut delta = next;
        let mut step = [0; 3];
        for axis in 0..3 {
            cell[axis] = (local[axis].floor() as usize).min(d.size[axis] - 1);
            if dir[axis] != 0. {
                let positive = dir[axis] > 0.;
                step[axis] = if positive { 1 } else { -1 };
                let wall = cell[axis] + usize::from(positive);
                let point = d.lower[axis] + wall as f64 * d.spacing[axis];
                next[axis] = ((point - origin[axis]) / dir[axis]).max(start);
                delta[axis] = d.spacing[axis] / dir[axis].abs();
            }
        }
        Some(Cursor {
            grid: self,
            cell,
            step,
            next,
            delta,
            start,
            exit,
        })
    }

    pub(super) fn optical_depth(&self, ray: &Ray, min: f32, max: f32, scattering: bool) -> DVec3 {
        let Some(mut cursor) = self.cursor(ray, min, max) else {
            return DVec3::ZERO;
        };
        let mut column = 0.;
        while cursor.start.is_finite() {
            column += f64::from(cursor.voxel().density) * (cursor.end() - cursor.start);
            cursor.advance();
        }
        let rate = if scattering {
            f64::from(self.medium.scattering)
        } else {
            0.
        };
        (self.medium.absorption.as_dvec3() + DVec3::splat(rate)) * column
    }
}

impl Cursor<'_> {
    fn end(&self) -> f64 {
        self.next.min_element().min(self.exit)
    }

    fn voxel(&self) -> Voxel {
        let [x, y, z] = self.cell;
        let [w, h, _] = self.grid.domain.size;
        self.grid.voxels[x + w * (y + h * z)]
    }

    fn advance(&mut self) {
        let stop = self.end();
        self.start = f64::INFINITY;
        if stop >= self.exit {
            return;
        }
        // Advance every coincident plane at edges and corners. A ray
        // starting on a negative-facing plane can have a zero first step.
        for axis in 0..3 {
            if self.next[axis] <= stop {
                let new = self.cell[axis].wrapping_add_signed(self.step[axis]);
                if new >= self.grid.domain.size[axis] {
                    return;
                }
                self.cell[axis] = new;
                self.next[axis] += self.delta[axis];
            }
        }
        self.start = stop;
    }
}

/// Integrated segment contribution and any sampled phase interaction.
#[derive(Clone, Copy)]
pub(in crate::trace) struct Flight {
    pub transmission: Vec3,
    pub emission: Vec3,
    pub collision: Option<(f32, Phase)>,
}

#[derive(Clone, Copy)]
enum Estimate {
    // Exact unscattered light, including attenuated self-emission.
    Ballistic,
    // Collision conditioned on there being one before the next surface.
    Scatter { tau: f64, select: f64 },
    // Ordinary path continuation. Survival accounts for scattering,
    // so only absorption multiplies throughput.
    Combined { tau: f64, select: f64, solid: DVec3 },
}

impl Flight {
    const EMPTY: Self = Self {
        transmission: Vec3::ONE,
        emission: Vec3::ZERO,
        collision: None,
    };
}

impl PreparedScene<'_> {
    /// Deterministic direct-light visibility includes both removal terms.
    /// Rays to analytic cards encountered by stochastic continuation have
    /// already survived scattering, so those only request absorption.
    pub(in crate::trace) fn grid_transmission(
        &self,
        ray: &Ray,
        min: f32,
        max: f32,
        scattering: bool,
    ) -> Vec3 {
        if self.volumes.is_empty() {
            return Vec3::ONE;
        }
        let depth = self
            .volumes
            .iter()
            .map(|v| v.optical_depth(ray, min, max, scattering))
            .sum::<DVec3>();
        (-depth).exp().as_vec3()
    }

    pub(in crate::trace) fn grid_flight(
        &self,
        ray: &Ray,
        min: f32,
        max: f32,
        media: &Media,
        sample: Sample,
        dim: usize,
    ) -> Flight {
        if self.volumes.is_empty() {
            return Flight::EMPTY;
        }
        // Homogeneous glass has its own free-flight clock. Use a separate
        // variate when a grid overlaps it, even if both scatter strongly.
        let u = if media.inside() {
            sample.interior(dim + 10).draw(74)
        } else {
            sample.draw(dim + 10)
        };
        self.march(
            ray,
            min,
            max,
            Estimate::Combined {
                tau: -f64::from(u).ln(),
                select: f64::from(sample.draw(dim + 6)),
                solid: media.absorption().as_dvec3(),
            },
        )
        .0
    }

    /// Separate direct transmission from a forced collision. Even very
    /// thin haze then contributes on every camera sample. Keep ordinary
    /// free flights on secondary rays so the path count stays bounded.
    pub(in crate::trace) fn camera_flights(
        &self,
        camera: &CameraSegment,
        sample: Sample,
    ) -> (Flight, Option<Flight>) {
        let max = camera.next.map_or(camera.far, |h| h.distance);
        let (through, depth) = self.march(&camera.ray, camera.near, max, Estimate::Ballistic);
        if depth == 0. {
            return (through, None);
        }
        // Invert the truncated exponential. log1p and expm1 preserve the
        // probability even in thin fog.
        let probability = -(-depth).exp_m1();
        let draw = Estimate::Scatter {
            tau: -(-f64::from(sample.draw(FIRST_BOUNCE + 10)) * probability).ln_1p(),
            select: f64::from(sample.draw(FIRST_BOUNCE + 6)),
        };
        let (mut event, _) = self.march(&camera.ray, camera.near, max, draw);
        event.transmission *= probability as f32;
        (through, event.collision.map(|_| event))
    }

    fn march(&self, ray: &Ray, min: f32, max: f32, estimate: Estimate) -> (Flight, f64) {
        let mut walks = self.volumes.iter().filter_map(|v| v.cursor(ray, min, max));
        let Some(first) = walks.next() else {
            return (Flight::EMPTY, 0.);
        };
        let Some(second) = walks.next() else {
            return integrate(&mut [first], estimate);
        };
        let Some(third) = walks.next() else {
            return integrate(&mut [first, second], estimate);
        };
        let mut cursors = vec![first, second, third];
        cursors.extend(walks);
        integrate(&mut cursors, estimate)
    }
}

fn integrate(cursors: &mut [Cursor<'_>], estimate: Estimate) -> (Flight, f64) {
    let (mut tau, select, solid) = match estimate {
        Estimate::Ballistic => (f64::INFINITY, 0., DVec3::ZERO),
        Estimate::Scatter { tau, select } => (tau, select, DVec3::ZERO),
        Estimate::Combined { tau, select, solid } => (tau, select, solid),
    };
    let mut scattering_depth = 0.;
    let mut t = cursors
        .iter()
        .map(|c| c.start)
        .fold(f64::INFINITY, f64::min);
    let mut depth = DVec3::ZERO;
    let mut emission = DVec3::ZERO;
    let mut collision = None;
    while t.is_finite() {
        let mut stop = f64::INFINITY;
        let mut absorption = DVec3::ZERO;
        let mut scattering = 0.;
        let mut source = DVec3::ZERO;
        for cursor in cursors.iter() {
            if cursor.start > t {
                stop = stop.min(cursor.start);
                continue;
            }
            stop = stop.min(cursor.end());
            let voxel = cursor.voxel();
            let medium = cursor.grid.medium;
            let density = f64::from(voxel.density);
            absorption += medium.absorption.as_dvec3() * density;
            scattering += f64::from(medium.scattering) * density;
            source += voxel.emission.as_dvec3();
        }
        if !stop.is_finite() {
            break;
        }
        let mut dt = stop - t;
        if tau < scattering * dt {
            dt = tau / scattering;
            // Choose the scattering component proportional to the local
            // rate, then use that same phase for direct and indirect MIS.
            let mut target = select * scattering;
            for cursor in cursors.iter().filter(|c| c.start <= t) {
                let rate =
                    f64::from(cursor.grid.medium.scattering) * f64::from(cursor.voxel().density);
                if target < rate {
                    collision = Some(((t + dt) as f32, cursor.grid.medium.phase));
                    break;
                }
                target -= rate;
            }
        }
        if matches!(estimate, Estimate::Ballistic) {
            scattering_depth += scattering * dt;
            absorption += DVec3::splat(scattering);
        }
        if !matches!(estimate, Estimate::Scatter { .. }) && source.max_element() > 0. {
            let integral =
                (absorption + solid).map(|s| if s == 0. { dt } else { -(-s * dt).exp_m1() / s });
            emission += (-(depth + solid * t)).exp() * source * integral;
        }
        depth += absorption * dt;
        if collision.is_some() {
            break;
        }
        tau -= scattering * dt;
        for cursor in cursors.iter_mut() {
            if cursor.start <= t && cursor.end() <= stop {
                cursor.advance();
            }
        }
        t = stop;
    }
    (
        Flight {
            transmission: (-depth).exp().as_vec3(),
            emission: emission.min(DVec3::splat(f64::from(f32::MAX))).as_vec3(),
            collision,
        },
        scattering_depth,
    )
}

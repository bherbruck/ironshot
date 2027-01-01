//! Monolithic pressure projection with six unconstrained degrees of
//! freedom per moving obstacle. Face velocities live on the MAC grid.
//! q is pressure integrated over time, divided by density and cell width.
//! A blocked face contributes m q n to the solid, where m = rho h^3
//! and n points from the open cell into the solid. This is precisely the
//! impulse missing from the telescoping sum of open-face gradients.

use super::{Grid, PressureImpulse, Walls};
use glam::{DMat3, DVec3, Mat3, Vec3};

#[derive(Default, Clone, Copy)]
struct Response {
    inv_mass: f64,
    inv_inertia: DMat3,
    linear: DVec3,
    angular: DVec3,
    // Accumulated over all projections and motion slices of one tick.
    impulse: DVec3,
    moment: DVec3,
}

/// One block of the pressure row's rigid velocity Jacobian. Multiple
/// faces can border the same body, particularly at voxelized corners.
#[derive(Default, Clone, Copy)]
struct Block {
    owner: usize,
    normal: DVec3,
    lever: DVec3,
}

pub(in crate::smoke) struct Exchange {
    grid: Grid,
    cell_mass: f64,
    response: Vec<Response>,
}

impl Exchange {
    pub(super) fn new(grid: Grid, density: f32, count: usize) -> Self {
        Self {
            grid,
            cell_mass: f64::from(density) * f64::from(grid.cell).powi(3),
            response: vec![Response::default(); count],
        }
    }

    pub(super) fn reset(&mut self) {
        self.response.fill(Response::default());
    }

    pub(super) fn mobility(&mut self, owner: usize, mass_inv: f32, inertia_inv: Mat3) {
        let body = &mut self.response[owner];
        body.inv_mass = f64::from(mass_inv);
        body.inv_inertia = inertia_inv.as_dmat3();
    }

    pub(super) fn impulse(&self, owner: usize) -> PressureImpulse {
        let body = self.response[owner];
        PressureImpulse {
            linear: body.impulse.as_vec3(),
            angular: body.moment.as_vec3(),
        }
    }

    /// Apply one SOR update to (A + m J M⁻¹ Jᵀ) q = -div.
    /// Maintaining the change in body twist as rows are visited implements
    /// the dense second term without ever allocating a dense matrix. It is
    /// important to include the diagonal even for a very light paddle.
    pub(in crate::smoke) fn relax(
        &mut self,
        walls: &Walls,
        i: usize,
        open: f32,
        rhs: f32,
        q: &mut f32,
    ) {
        let motion = walls.motion.as_ref().expect("coupled wall state");
        let [_, row, slab] = self.grid.strides;
        let cell = Vec3::new(
            (i % row) as f32,
            ((i % slab) / row) as f32,
            (i / slab) as f32,
        );
        let center = self.grid.world(cell).as_dvec3();
        let mut blocks = [Block::default(); 6];
        let mut count = 0;
        for (axis, stride) in self.grid.strides.into_iter().enumerate() {
            for (neighbor, sign) in [(i - stride, -1.), (i + stride, 1.)] {
                let Some(id) = motion.owner[neighbor].checked_sub(1) else {
                    continue;
                };
                let owner = usize::from(id);
                let slot = blocks[..count]
                    .iter()
                    .position(|b| b.owner == owner)
                    .unwrap_or_else(|| {
                        blocks[count].owner = owner;
                        count += 1;
                        count - 1
                    });
                blocks[slot].normal[axis] += sign;
            }
        }

        let mut diagonal = f64::from(open);
        let mut residual = f64::from(rhs) - diagonal * f64::from(*q);
        for block in &mut blocks[..count] {
            let body = &self.response[block.owner];
            let arm = center - motion.poses[block.owner].position.as_dvec3();
            // Moving the application point along the normal leaves r × n
            // unchanged, so the cell center also works for summed faces.
            block.lever = arm.cross(block.normal);
            residual -= block.normal.dot(body.linear) + block.lever.dot(body.angular);
            diagonal += self.cell_mass
                * (block.normal.length_squared() * body.inv_mass
                    + block.lever.dot(body.inv_inertia * block.lever));
        }
        if diagonal <= 0. {
            return;
        }
        let old = f64::from(*q);
        *q = (old + 1.55 * residual / diagonal) as f32;
        // Use the actual rounded pressure change. The sum telescopes to
        // the very same q used by the final gas velocity correction.
        let impulse = self.cell_mass * (f64::from(*q) - old);
        for block in &blocks[..count] {
            let body = &mut self.response[block.owner];
            let j = impulse * block.normal;
            let k = impulse * block.lever;
            body.impulse += j;
            body.moment += k;
            body.linear += body.inv_mass * j;
            body.angular += body.inv_inertia * k;
        }
    }

    pub(in crate::smoke) fn apply(&mut self, walls: &mut Walls) {
        let poses = &mut walls.motion.as_mut().expect("coupled wall state").poses;
        for (pose, body) in poses.iter_mut().zip(&mut self.response) {
            pose.velocity += body.linear.as_vec3();
            pose.angular_velocity += body.angular.as_vec3();
            body.linear = DVec3::ZERO;
            body.angular = DVec3::ZERO;
        }
    }
}

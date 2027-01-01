//! Vertex trajectories over a single shape-key and orientation span.
//! In the unrotated frame simultaneous linear scale and local deformation
//! produce a quadratic. Slerp then carries that curve around the pivot.
use super::super::Sample;
use super::{
    DVec3, MeshCollider, Motion, SimulationError,
    ccd::{
        self, Hit,
        curve::{self, Point},
    },
};
use glam::DQuat;

#[derive(Clone, Copy)]
struct Vertex {
    start: DVec3,
    delta: DVec3,
    bend: DVec3,
}

#[derive(Default)]
pub(super) struct Trajectory {
    center: DVec3,
    translation: DVec3,
    turn: DVec3,
    vertices: Vec<Vertex>,
    acceleration: f64,
    angular_term: f64,
    quadratic_term: f64,
}

impl Trajectory {
    pub fn update(
        &mut self,
        model: &MeshCollider,
        from: &Sample<'_>,
        to: &Sample<'_>,
        vertices: &[Motion],
    ) {
        let a = from.pose.rotation.as_dquat().normalize();
        let b = to.pose.rotation.as_dquat().normalize();
        let mut q = b * a.conjugate();
        if q.w < 0. {
            q = -q;
        }
        self.turn = q.to_scaled_axis();
        self.acceleration = 0.;
        self.angular_term = 0.;
        self.quadratic_term = 0.;
        self.vertices.clear();
        let ds = to.pose.scale - from.pose.scale;
        if self.turn == DVec3::ZERO && (ds == glam::Vec3::ZERO || model.shapes.is_empty()) {
            return;
        }
        self.center = from.pose.translation.as_dvec3();
        self.translation = to.pose.translation.as_dvec3() - self.center;
        for (i, m) in vertices.iter().enumerate() {
            let start = m.start - self.center;
            let end = q.conjugate() * (m.end - to.pose.translation.as_dvec3());
            let bend = a
                * (ds
                    * model
                        .transform
                        .transform_vector3(to.local(i) - from.local(i)))
                .as_dvec3();
            let delta = end - start;
            let sweep = self.turn.length();
            let reach = start.length().max(end.length()) + bend.length() * 0.25;
            let angular = sweep * reach + 2. * (delta.length() + bend.length());
            self.angular_term = self.angular_term.max(angular);
            self.quadratic_term = self.quadratic_term.max(2. * bend.length());
            let curvature = sweep * angular + 2. * bend.length();
            self.acceleration = self.acceleration.max(curvature);
            self.vertices.push(Vertex { start, delta, bend });
        }
    }

    pub fn deviation(&self) -> f64 {
        self.acceleration / 8.
    }

    fn sample<const B: usize>(&self, ids: [usize; B], t: f64) -> [Point; B] {
        let rotation = DQuat::from_scaled_axis(self.turn * t);
        let center = self.center + self.translation * t;
        ids.map(|i| {
            let Vertex { start, delta, bend } = self.vertices[i];
            let radial = rotation * (start + (delta + bend * (t - 1.)) * t);
            Point {
                position: center + radial,
                velocity: self.translation
                    + self.turn.cross(radial)
                    + rotation * (delta + bend * (2. * t - 1.)),
            }
        })
    }

    pub fn sweep<const A: usize, const B: usize>(
        &self,
        moving: [Motion; A],
        ids: [usize; B],
        vertices: &[Motion],
        radius: f64,
        epsilon: f64,
        witness: impl Fn([DVec3; A], [DVec3; B]) -> (DVec3, DVec3),
    ) -> Result<Option<Hit>, SimulationError> {
        if self.acceleration == 0. {
            return Ok(ccd::sweep(
                moving,
                ids.map(|i| vertices[i]),
                radius,
                epsilon,
                witness,
            ));
        }
        let at = |t| {
            (
                moving.map(|m| Point {
                    position: m.start.lerp(m.end, t),
                    velocity: m.end - m.start,
                }),
                self.sample(ids, t),
            )
        };
        let bound =
            |n: DVec3| self.quadratic_term + self.angular_term * self.turn.cross(n).length();
        let Some(hit) = curve::sweep(at, bound, radius, epsilon, witness)
            .map_err(|_| SimulationError::ContactBudget)?
        else {
            return Ok(None);
        };
        // Continue along the contact tangent for the remaining fraction
        // of this slice. Use instantaneous surface velocity for restitution
        // and friction, even when the tip turns away before the endpoint.
        let surface = hit.surface.position + hit.surface.velocity * (1. - hit.time);
        let end = ccd::blend(moving.map(|m| m.end), hit.weights);
        let depth = radius - hit.normal.dot(end - surface);
        Ok((depth >= -epsilon).then_some(Hit {
            time: hit.time,
            depth: depth.max(0.),
            normal: hit.normal,
            weights: hit.weights,
            surface,
            travel: hit.surface.velocity,
            tolerance: epsilon,
        }))
    }
}

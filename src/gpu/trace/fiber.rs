//! Bind the same UV sections as the CPU integrator. Upload transformed
//! offsets from each ring centre, so the shader can measure the actual
//! projected width of a polygon without subtracting large world positions.
use super::{GpuError, GpuPathTracer, atlas::Atlas};
use crate::{
    Instance, Scene,
    hair::{Fiber, FiberError},
    trace::fiber::Binding,
};
use std::{collections::BTreeMap, f32::consts::PI};

pub(super) type Models = BTreeMap<usize, Fiber>;

impl GpuPathTracer {
    /// Override the scattering of one tube or ribbon in [Scene::instances].
    /// The zero-based index stays bound across animation frames. Meshes
    /// must preserve the UV rows of [crate::geometry::strands]. The base
    /// material provides emission and alpha coverage and must be opaque
    /// to glass transmission. A changed model restarts accumulation.
    pub fn set_fiber(
        &mut self,
        scene: &Scene,
        index: usize,
        model: Fiber,
    ) -> Result<(), FiberError> {
        let part = scene.instances.get(index).ok_or(FiberError::Instance)?;
        Binding::new(part, index, model)?;
        if self.bindings.fibers.insert(index, model) != Some(model) {
            self.reset();
        }
        Ok(())
    }

    /// Restore the scene's material scattering on all strands. Clear
    /// bindings before switching to a scene with different instance order.
    pub fn clear_fibers(&mut self) {
        if !self.bindings.fibers.is_empty() {
            self.bindings.fibers.clear();
            self.reset();
        }
    }
}

impl Atlas {
    pub(super) fn fiber(
        &mut self,
        part: &Instance,
        index: usize,
        model: Fiber,
    ) -> Result<u32, GpuError> {
        let binding = Binding::new(part, index, model)
            .map_err(|e| GpuError::Validation(format!("fibre instance {index}: {e}")))?;
        let columns = binding.columns;
        let sides = if binding.tube { columns - 1 } else { 0 };
        let stride = 4 + 3 * sides.max(1);
        let words = stride
            .checked_mul(binding.rows.len())
            .and_then(|n| n.checked_add(24))
            .ok_or(GpuError::Limit("fibre atlas"))?;
        let offset = self.offset(words)?;

        // Precompute angle-independent lobe parameters once per object.
        // Six four-word records precede the table of root-to-tip sections.
        let b = model.longitudinal;
        let v = (0.726 * b + 0.812 * b * b + 3.7 * b.powi(20)).powi(2);
        let b = model.azimuthal;
        let scale = (PI / 8.).sqrt() * (0.265 * b + 1.194 * b * b + 5.372 * b.powi(22));
        let variance = [v, 0.25 * v, 4. * v, 4. * v];
        let shifts = [-2., 1., 4., 0.].map(|k| k * model.tilt);
        self.data.extend(
            model
                .absorption
                .extend(model.ior)
                .to_array()
                .map(f32::to_bits),
        );
        self.data.extend([
            scale.to_bits(),
            (0.5 * PI / scale).tanh().to_bits(),
            columns as u32,
            sides as u32,
        ]);
        self.data.extend(variance.map(f32::to_bits));
        self.data
            .extend(variance.map(|v| (-(-2. / v).exp_m1()).to_bits()));
        self.data.extend(shifts.map(|x| x.sin().to_bits()));
        self.data.extend(shifts.map(|x| x.cos().to_bits()));

        for (i, row) in binding.rows.iter().enumerate() {
            let start = i * columns;
            self.data.extend(row.tangent.to_array().map(f32::to_bits));
            self.data.push(row.strand);
            if binding.tube {
                for &position in &part.mesh.positions()[start..start + sides] {
                    let delta = part.transform.transform_vector3(position - row.center);
                    self.data.extend(delta.to_array().map(f32::to_bits));
                }
            } else {
                self.data.extend(row.across.to_array().map(f32::to_bits));
            }
        }
        Ok(offset)
    }

    /// Retain the standard first six UV words for masks and emission.
    /// Original vertex indices address the rings after BVH reordering.
    pub(super) fn fiber_triangle(
        &mut self,
        part: &Instance,
        indices: [u32; 3],
    ) -> Result<u32, GpuError> {
        let uv = part.mesh.uvs().expect("validated strand UVs");
        let offset = self.offset(9)?;
        for id in indices {
            self.data
                .extend(uv[id as usize].to_array().map(f32::to_bits));
        }
        self.data.extend(indices);
        Ok(offset)
    }
}

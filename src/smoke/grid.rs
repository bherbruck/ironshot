use std::ops::{Add, Mul};

use glam::{Vec3, Vec4};

use super::{Plume, SmokeError};

/// One open ghost layer around each axis. First physical sample at (1,1,1).
#[derive(Clone, Copy)]
pub(super) struct Grid {
    pub min: Vec3,
    pub max: Vec3,
    pub cell: f32,
    pub len: usize,
    pub strides: [usize; 3],
    size: [usize; 3],
    pub limit: Vec3,
}

impl Grid {
    pub fn limit_sample(&self, data: &[Vec4], p: Vec3, estimate: Vec4) -> Vec4 {
        // Called only for nonzero samples within the interpolation domain.
        let [x, y, z] = p.as_uvec3().to_array().map(|n| n as usize);
        let [_, r, s] = self.strides;
        let i = x + y * r + z * s;
        let mut low = data[i];
        let mut high = data[i];
        for k in [1, r, r + 1, s, s + 1, s + r, s + r + 1] {
            low = low.min(data[i + k]);
            high = high.max(data[i + k]);
        }
        estimate.clamp(low, high)
    }
    pub fn new(config: &Plume) -> Result<Self, SmokeError> {
        let [x, y, z] = config.cells.map(|n| n as usize);
        let cell = config.cell_size;
        let min = config.min;
        let extent = Vec3::new(x as f32, y as f32, z as f32);
        let max = min + extent * cell;
        if x.min(y).min(z) < 4
            || x.max(y).max(z) > 512
            || x * y * z > 1 << 21
            || !min.is_finite()
            || !max.is_finite()
            || !max.cmpgt(min).all()
            || !cell.recip().is_finite()
        {
            return Err(SmokeError::Grid);
        }
        let slice = (x + 2) * (y + 2);
        Ok(Self {
            min,
            max,
            cell,
            len: slice * (z + 2),
            strides: [1, x + 2, slice],
            size: [x, y, z],
            limit: extent + Vec3::ONE,
        })
    }

    pub fn local(self, p: Vec3) -> Vec3 {
        (p - self.min) / self.cell + Vec3::splat(0.5)
    }

    pub fn world(self, p: Vec3) -> Vec3 {
        self.min + (p - 0.5) * self.cell
    }

    /// Each vector component lives on its cell's positive face.
    pub fn flow(self, data: &[Vec3], p: Vec3) -> Vec3 {
        Vec3::from_array(std::array::from_fn(|k| {
            self.sample(data, p - 0.5 * Vec3::AXES[k])[k]
        }))
    }

    pub fn centered(self, data: &[Vec3], i: usize) -> Vec3 {
        0.5 * (data[i] + Vec3::from_array(std::array::from_fn(|k| data[i - self.strides[k]][k])))
    }

    pub fn color(&self, parity: usize, mut visit: impl FnMut(usize)) {
        let [nx, ny, nz] = self.size;
        for z in 1..=nz {
            for y in 1..=ny {
                let base = z * self.strides[2] + y * self.strides[1];
                let start = 1 + ((y + z + parity) & 1);
                for x in (start..=nx).step_by(2) {
                    visit(base + x);
                }
            }
        }
    }

    pub fn each(&self, mut visit: impl FnMut(usize, Vec3)) {
        let [nx, ny, nz] = self.size;
        for z in 1..=nz {
            for y in 1..=ny {
                let base = z * self.strides[2] + y * self.strides[1];
                for x in 1..=nx {
                    visit(base + x, Vec3::new(x as f32, y as f32, z as f32));
                }
            }
        }
    }

    #[inline]
    pub fn sample<T>(&self, data: &[T], p: Vec3) -> T
    where
        T: Copy + Default + Mul<f32, Output = T> + Add<Output = T>,
    {
        if !p.cmpge(Vec3::ZERO).all() || !p.cmplt(self.limit).all() {
            return T::default();
        }
        let [x, y, z] = p.as_uvec3().to_array().map(|n| n as usize);
        let [_, row, slice] = self.strides;
        let at = x + y * row + z * slice;
        let w = p - p.floor();
        let line = |i: usize| data[i] * (1.0 - w.x) + data[i + 1] * w.x;
        let plane = |i: usize| line(i) * (1.0 - w.y) + line(i + row) * w.y;
        plane(at) * (1.0 - w.z) + plane(at + slice) * w.z
    }
}

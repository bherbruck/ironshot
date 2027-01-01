//! Small symmetric eigensystems for projective fits, plus the dense
//! camera Schur complement. All geometry is computed in double precision.

use glam::{DMat3, DVec3};

#[derive(Clone)]
pub(super) struct Normal<const N: usize>([[f64; N]; N]);

impl<const N: usize> Default for Normal<N> {
    fn default() -> Self {
        Self([[0.; N]; N])
    }
}

impl<const N: usize> Normal<N> {
    pub fn add(&mut self, row: [f64; N]) {
        for i in 0..N {
            for j in i..N {
                self.0[i][j] += row[i] * row[j];
            }
        }
    }

    /// Cyclic Jacobi rotations on the upper triangle. Return eigenvectors
    /// as rows, paired with eigenvalues in ascending order.
    fn basis(self) -> [(f64, [f64; N]); N] {
        let mut a = self.0;
        let mut v = [[0.; N]; N];
        for (i, row) in v.iter_mut().enumerate() {
            row[i] = 1.;
        }
        let scale = (0..N).map(|i| a[i][i].abs()).fold(0., f64::max);
        for _ in 0..40 {
            let mut changed = false;
            for p in 0..N {
                for q in p + 1..N {
                    if a[p][q].abs() <= 1e-15 * scale {
                        continue;
                    }
                    changed = true;
                    let tau = (a[q][q] - a[p][p]) / (2. * a[p][q]);
                    let t = tau.signum() / (tau.abs() + tau.hypot(1.));
                    let c = 1. / t.hypot(1.);
                    let s = t * c;
                    let rotate = |x: f64, y: f64| (c * x - s * y, s * x + c * y);
                    a[p][p] -= t * a[p][q];
                    a[q][q] += t * a[p][q];
                    a[p][q] = 0.;
                    for k in 0..N {
                        (v[p][k], v[q][k]) = rotate(v[p][k], v[q][k]);
                        if k == p || k == q {
                            continue;
                        }
                        let x = a[p.min(k)][p.max(k)];
                        let y = a[q.min(k)][q.max(k)];
                        (a[p.min(k)][p.max(k)], a[q.min(k)][q.max(k)]) = rotate(x, y);
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let mut result = std::array::from_fn(|i| (a[i][i], v[i]));
        result.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        result
    }

    /// A projective fit requires one null direction, not a whole null plane.
    pub fn null(self) -> Option<[f64; N]> {
        let b = self.basis();
        (b[1].0 > b[N - 1].0 * 1e-11 && b[N - 1].0.is_finite()).then_some(b[0].1)
    }
}

/// Build right-handed left and right singular bases, strongest axes first.
/// Rank two suffices for both essential matrices and surveyed triangles.
pub(super) fn bases(m: DMat3) -> Option<(DMat3, DMat3, f64)> {
    let mut n = Normal::<3>::default();
    for row in 0..3 {
        n.add(m.row(row).to_array());
    }
    let [_, (mid, b), (hi, a)] = n.basis();
    if mid <= 1e-12 * hi {
        return None;
    }
    let v = DVec3::from_array(a);
    let w = DVec3::from_array(b);
    let x = (m * v).try_normalize()?;
    let z = x.cross(m * w).try_normalize()?;
    let left = DMat3::from_cols(x, z.cross(x), z);
    let right = DMat3::from_cols(v, w, v.cross(w));
    Some((left, right, (mid / hi).sqrt()))
}

/// Replace the lower triangle with L such that A = L L^T.
pub(super) fn cholesky(a: &mut [f64], n: usize) -> bool {
    debug_assert_eq!(a.len(), n * n);
    for i in 0..n {
        for j in 0..=i {
            let mut sum = a[i * n + j];
            for k in 0..j {
                sum -= a[i * n + k] * a[j * n + k];
            }
            if i == j {
                if !sum.is_finite() || sum <= 0. {
                    return false;
                }
                a[i * n + i] = sum.sqrt();
            } else {
                a[i * n + j] = sum / a[j * n + j];
            }
        }
    }
    true
}

/// Solve L x = rhs, skipping known leading zeros in the right-hand side.
pub(super) fn forward(a: &[f64], rhs: &mut [f64], start: usize) {
    let n = rhs.len();
    for i in start..n {
        for j in start..i {
            rhs[i] -= a[i * n + j] * rhs[j];
        }
        rhs[i] /= a[i * n + i];
    }
}

/// Solve an SPD system in place by Cholesky factorization.
pub(in super::super) fn solve(a: &mut [f64], rhs: &mut [f64]) -> bool {
    let n = rhs.len();
    if !cholesky(a, n) {
        return false;
    }
    forward(a, rhs, 0);
    for i in (0..n).rev() {
        for j in i + 1..n {
            rhs[i] -= a[j * n + i] * rhs[j];
        }
        rhs[i] /= a[i * n + i];
    }
    rhs.iter().all(|v| v.is_finite())
}

pub(super) fn outer(a: DVec3, b: DVec3) -> DMat3 {
    DMat3::from_cols(a * b.x, a * b.y, a * b.z)
}

/// Local deterministic samples without replacement. All hypotheses use
/// the same sequence on retries and independent solves.
pub(super) struct Samples(pub u32);
impl Samples {
    pub fn draw<const N: usize>(&mut self, len: usize) -> [usize; N] {
        debug_assert!(len >= N);
        let mut ids = [0; N];
        for i in 0..N {
            loop {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 17;
                self.0 ^= self.0 << 5;
                let index = self.0 as usize % len;
                if !ids[..i].contains(&index) {
                    ids[i] = index;
                    break;
                }
            }
        }
        ids
    }
}

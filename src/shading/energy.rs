//! Multiple scattering approximation for opaque conductors. The table
//! integrates *correlated* Smith GGX for unit Fresnel (tools/ggx_energy.py).
//! Anisotropic finishes use the equal-area isotropic slope for this estimate.
//! The directional gain depends on the view, so it is not reciprocal.

use glam::Vec3;

const STEPS: usize = 64;
const STRIDE: usize = STEPS + 2;
pub(crate) static TABLE: &[u8; (STEPS + 1) * STRIDE * 4] = include_bytes!("ggx_energy.bin");

#[inline]
fn read(i: usize) -> f32 {
    f32::from_le_bytes(TABLE.as_chunks::<4>().0[i])
}

#[inline]
fn interval(x: f32) -> (usize, f32) {
    let u = x * STEPS as f32;
    let i = (u as usize).min(STEPS - 1);
    (i, u - i as f32)
}

#[inline]
fn energy(mu: f32, roughness: f32) -> (f32, f32) {
    let alpha = roughness * roughness;
    let (x, tx) = interval((mu / (mu + alpha * (1. - mu))).sqrt());
    let (y, ty) = interval(roughness);
    let start = y * STRIDE;
    let row = |i| read(i) + tx * (read(i + 1) - read(i));
    let a = row(start + x);
    let b = row(start + STRIDE + x);
    let avg = read(start + STRIDE - 1);
    (
        a + ty * (b - a),
        avg + ty * (read(start + 2 * STRIDE - 1) - avg),
    )
}

/// Restore light lost to secondary facet reflections. The Schlick average
/// weights successive bounces by the material's per-channel reflectance.
#[inline]
pub(super) fn metal_gain(mu: f32, roughness: f32, color: Vec3) -> Vec3 {
    if roughness == 0. {
        return Vec3::ONE;
    }
    let (e, avg) = energy(mu.clamp(0., 1.), roughness);
    let f = color.min(Vec3::ONE).lerp(Vec3::ONE, 1. / 21.);
    let multiple = f * avg / (Vec3::ONE - f * (1. - avg));
    Vec3::ONE + multiple * (e.recip() - 1.)
}

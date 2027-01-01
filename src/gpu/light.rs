//! Packed light buffers shared by preview and path tracing.
use crate::Lighting;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;

// direction.w distinguishes directional (0), area (+1) and punctual (-1).
// Only rectangle lights are considered during direct hit tests.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Light {
    direction: [f32; 4],
    radiance: [f32; 4],
    u: [f32; 4],
    v: [f32; 4],
}

impl Light {
    pub(super) fn delta(scene: &Lighting) -> Vec<Self> {
        let mut lights = Vec::with_capacity(scene.lights.len() + scene.punctual.len());
        lights.extend(scene.lights.iter().map(|l| Self {
            direction: l.direction.extend(0.).into(),
            radiance: l.radiance.extend(0.).into(),
            ..Self::zeroed()
        }));
        lights.extend(scene.punctual.iter().map(|l| {
            let (axis, edge, width) = l.spot.map_or((Vec3::ZERO, 0., 0.), |s| {
                let outer = s.outer.cos();
                (
                    s.direction,
                    outer,
                    (s.inner.cos() - outer).max(f32::EPSILON),
                )
            });
            Self {
                direction: l.position.extend(-1.).into(),
                radiance: l.intensity.extend(l.range.unwrap_or(0.)).into(),
                u: axis.extend(edge).into(),
                v: [width, 0., 0., 0.],
            }
        }));
        lights
    }

    pub(super) fn all(scene: &Lighting) -> Vec<Self> {
        let mut lights = Self::delta(scene);
        lights.extend(scene.areas.iter().map(|l| Self {
            direction: l.center.extend(1.).into(),
            radiance: l.radiance.extend(if l.two_sided { 1. } else { 0. }).into(),
            u: l.u.extend(0.).into(),
            v: l.v.extend(0.).into(),
        }));
        lights
    }
}

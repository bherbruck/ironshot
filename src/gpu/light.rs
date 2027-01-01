//! Packed light buffers shared by preview and path tracing.
use crate::{Lighting, shading::AreaShape};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;

// direction.w distinguishes directional (0), rectangle (1), ellipse (2)
// and punctual (-1). Only the two positive tags participate in ray hits.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Light {
    direction: [f32; 4],
    radiance: [f32; 4],
    u: [f32; 4],
    v: [f32; 4],
}

impl Light {
    pub(super) fn all(scene: &Lighting) -> Vec<Self> {
        let mut lights =
            Vec::with_capacity(scene.lights.len() + scene.punctual.len() + scene.areas.len());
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
        lights.extend(scene.areas.iter().map(|l| {
            let tag = match l.shape {
                AreaShape::Rectangle => 1.,
                AreaShape::Ellipse => 2.,
            };
            let (cotangent, normalization) = l.spread_coefficients();
            Self {
                direction: l.center.extend(tag).into(),
                radiance: l.radiance.extend(if l.two_sided { 1. } else { 0. }).into(),
                u: l.u.extend(cotangent).into(),
                v: l.v.extend(normalization).into(),
            }
        }));
        lights
    }
}

//! Conservative upper bounds for single-sampled fragment lists. Scissor
//! splits are planned before encoding, with no GPU readback or retry loop.
use crate::{Camera, Scene, gpu::GpuError, shading::AlphaMode};
use glam::{Mat4, Vec2, Vec3, vec2};
use wgpu::{Device, Extent3d};

const NODE_BYTES: u64 = 32;
const SCRATCH_BYTES: u64 = 64 << 20;
// Extremely high overdraw can otherwise create an unbounded command stream.
const MAX_TILES: usize = 4096;

pub(in crate::gpu) struct Plan {
    pub size: Extent3d,
    pub tiles: Vec<[u32; 4]>,
    pub links: u64,
    pub fragments: u64,
}

// Half-open pixel bounds. A clipped triangle crossing w=0 can reach
// anywhere in the viewport. Away from the eye, extrema occur at vertices.
#[derive(Clone, Copy, Default)]
struct Rect {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl Rect {
    fn project(self, points: [Vec3; 3], model: Mat4, vp: Mat4, error_bound: Mat4) -> Self {
        let vertices = points.map(|point| {
            let p = point.extend(1.);
            let clip = vp * (model * p);
            // Allow either fused or separate multiply-adds in the shader,
            // even with cancellation between large world coordinates.
            let error = (error_bound * p.abs()).max_element();
            (clip, error)
        });
        // Otherwise each triangle behind the eye would reserve space
        // for one fragment at every pixel in the viewport.
        if vertices.iter().all(|(p, e)| p.z < -*e)
            || vertices.iter().all(|(p, e)| p.z > p.w + 2. * e)
        {
            return Self::default();
        }
        let mut min = Vec2::ONE;
        let mut max = Vec2::NEG_ONE;
        for (clip, error) in vertices {
            if !clip.is_finite() || clip.w <= error {
                return self;
            }
            let ndc = vec2(clip.x, -clip.y) / clip.w;
            let pad = (Vec2::ONE + ndc.abs()) * (error / (clip.w - error));
            if !pad.is_finite() {
                return self;
            }
            min = min.min(ndc - pad);
            max = max.max(ndc + pad);
        }
        let half = vec2(self.right as f32, self.bottom as f32) * 0.5;
        let low = (min + Vec2::ONE) * half - Vec2::ONE;
        let high = (max + Vec2::ONE) * half + Vec2::ONE;
        Self {
            left: low.x as u32,
            top: low.y as u32,
            right: (high.x.ceil() as u32).min(self.right),
            bottom: (high.y.ceil() as u32).min(self.bottom),
        }
    }

    fn intersection(self, other: &Self) -> u64 {
        let w = self
            .right
            .min(other.right)
            .saturating_sub(self.left.max(other.left));
        let h = self
            .bottom
            .min(other.bottom)
            .saturating_sub(self.top.max(other.top));
        u64::from(w) * u64::from(h)
    }
}

impl Plan {
    fn split(&mut self, rect: Rect, bounds: &[Rect], capacity: u64) -> Result<(), GpuError> {
        let Rect {
            left,
            top,
            right,
            bottom,
        } = rect;
        let w = right - left;
        let h = bottom - top;
        let pixels = u64::from(w) * u64::from(h);
        let mut nodes = 0;
        for b in bounds {
            nodes += rect.intersection(b);
            if nodes > capacity {
                break;
            }
        }
        if nodes <= capacity && pixels <= capacity {
            if self.tiles.len() >= MAX_TILES {
                return Err(GpuError::Limit("transparent preview exceeds 4096 tiles"));
            }
            self.tiles.push([left, top, w, h]);
            self.links = self.links.max(4 * (1 + pixels));
            self.fragments = self.fragments.max(NODE_BYTES * nodes.max(1));
            return Ok(());
        }
        if w == 1 && h == 1 {
            return Err(GpuError::Limit(
                "too many transparent triangles over a pixel",
            ));
        }
        let (first, second) = if w >= h {
            let mid = left + w / 2;
            (Rect { right: mid, ..rect }, Rect { left: mid, ..rect })
        } else {
            let mid = top + h / 2;
            (
                Rect {
                    bottom: mid,
                    ..rect
                },
                Rect { top: mid, ..rect },
            )
        };
        self.split(first, bounds, capacity)?;
        self.split(second, bounds, capacity)
    }
}

pub(in crate::gpu) fn plan(
    device: &Device,
    scene: &Scene,
    camera: &Camera,
    size: Extent3d,
) -> Result<Option<Plan>, GpuError> {
    let mut blended = scene
        .instances
        .iter()
        .filter(|i| i.visible && i.material.alpha_mode == AlphaMode::Blend)
        .peekable();
    if blended.peek().is_none() {
        return Ok(None);
    }
    let limits = device.limits();
    if limits.max_storage_buffers_per_shader_stage < 5 {
        return Err(GpuError::Limit(
            "transparent preview requires five fragment storage buffers",
        ));
    }
    let capacity = limits
        .max_storage_buffer_binding_size
        .min(limits.max_buffer_size)
        .min(SCRATCH_BYTES)
        / NODE_BYTES;
    let viewport = Rect {
        left: 0,
        top: 0,
        right: size.width,
        bottom: size.height,
    };
    let vp = camera.view_projection(size.width as f32 / size.height as f32);
    let mut bounds = Vec::new();
    for instance in blended {
        let model = instance.transform;
        let error_bound = (vp.abs() * model.abs()) * 1e-5;
        let vertices = instance.mesh.positions();
        for indices in instance.mesh.indices() {
            let rect = viewport.project(
                indices.map(|i| vertices[i as usize]),
                model,
                vp,
                error_bound,
            );
            if rect.right > rect.left && rect.bottom > rect.top {
                bounds.push(rect);
            }
        }
    }
    if bounds.is_empty() {
        return Ok(None);
    }
    let mut plan = Plan {
        size,
        tiles: Vec::new(),
        links: 0,
        fragments: 0,
    };
    plan.split(viewport, &bounds, capacity)?;
    Ok(Some(plan))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scissors_cover_odd_sizes_exactly_and_bound_both_buffers() {
        let full = Rect {
            right: 7,
            bottom: 5,
            ..Rect::default()
        };
        let left = Rect { right: 3, ..full };
        let mut plan = Plan {
            size: Extent3d::default(),
            tiles: Vec::new(),
            links: 0,
            fragments: 0,
        };
        plan.split(full, &[full, left], 6).unwrap();
        let mut visits = [0; 35];
        for [x, y, w, h] in plan.tiles {
            for j in y..y + h {
                for i in x..x + w {
                    visits[(i + 7 * j) as usize] += 1;
                }
            }
        }
        assert_eq!(visits, [1; 35]);
        assert!(plan.links <= 4 * 7);
        assert!(plan.fragments <= NODE_BYTES * 6);
    }

    #[test]
    fn single_pixel_overflow_is_an_explicit_error() {
        let pixel = Rect {
            right: 1,
            bottom: 1,
            ..Rect::default()
        };
        let mut plan = Plan {
            size: Extent3d::default(),
            tiles: Vec::new(),
            links: 0,
            fragments: 0,
        };
        assert!(matches!(
            plan.split(pixel, &[pixel; 5], 4),
            Err(GpuError::Limit(_))
        ));
    }
}

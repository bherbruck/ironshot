//! Per-pixel visibility for the blend pass. A worker stores its current
//! band's fragments contiguously. Each pixel owns a linked list of indices
//! into that storage, so there is no per-pixel allocation or layer limit.
use super::{Hit, Pass, ROWS, Triangle, Window};
use glam::{DVec3, Vec3};

const END: usize = usize::MAX;

// Aim for 4 MiB of fragment storage per active worker on 64-bit hosts.
// A single row can exceed the target. Keep all fragments in that case.
pub(super) fn strip_rows(indices: &[usize], triangles: &[Triangle]) -> usize {
    let per_row = indices.iter().fold(0usize, |width, &index| {
        let tri = &triangles[index];
        width.saturating_add(tri.end[0] - tri.begin[0])
    });
    (131_072 / per_row.max(1)).clamp(1, ROWS)
}

struct Layer {
    hit: Hit,
    next: usize,
    depth: f32,
    alpha: f32,
}

#[derive(Default)]
pub(super) struct Layers {
    heads: Vec<usize>,
    fragments: Vec<Layer>,
    order: Vec<usize>,
}

pub(super) struct Composite {
    pub hit: Hit,
    pub depth: f32,
    pub rgb: Vec3,
    pub alpha: u8,
}

impl Layers {
    pub fn gather(
        &mut self,
        indices: &[usize],
        pass: &Pass<'_>,
        window: Window,
        depth: &mut [f32],
        hits: &mut [Hit],
    ) {
        self.heads.clear();
        self.heads.resize(depth.len(), END);
        self.fragments.clear();
        for &index in indices {
            let tri = &pass.triangles[index];
            let instance = &pass.scene.instances[tri.instance];
            let uniform = instance
                .textures
                .is_none()
                .then(|| instance.material.coverage(1.));
            tri.cover::<true>(index, window, depth, hits, |pixel, depth, hit| {
                let alpha =
                    uniform.unwrap_or_else(|| instance.coverage(tri.source, tri.weights(hit)));
                if alpha > 0. {
                    let next = std::mem::replace(&mut self.heads[pixel], self.fragments.len());
                    self.fragments.push(Layer {
                        hit,
                        next,
                        depth,
                        alpha,
                    });
                }
                false
            });
        }
    }

    pub fn has(&self, pixel: usize) -> bool {
        self.heads[pixel] != END
    }

    pub fn resolve(&mut self, pixel: usize, pass: &Pass<'_>, opaque: Option<Hit>) -> Composite {
        self.order.clear();
        let mut next = self.heads[pixel];
        while next != END {
            self.order.push(next);
            next = self.fragments[next].next;
        }
        self.order.sort_unstable_by(|&i, &j| {
            let a = &self.fragments[i];
            let b = &self.fragments[j];
            if a.depth == b.depth {
                a.hit.triangle.cmp(&b.hit.triangle)
            } else {
                a.depth.total_cmp(&b.depth)
            }
        });

        // Front to back in scene-linear light. Accumulate coverage directly
        // to keep even a very small first alpha when unpremultiplying.
        // Track transmission separately so a bright source behind many
        // layers can still contribute after summed coverage rounds to 1.
        let mut rgb = DVec3::ZERO;
        let mut alpha = 0.0;
        let mut remaining = 1.0;
        for &index in &self.order {
            let layer = &self.fragments[index];
            let weight = remaining * f64::from(layer.alpha);
            rgb += layer.hit.shade(pass).as_dvec3() * weight;
            alpha += weight;
            remaining *= 1. - f64::from(layer.alpha);
            if remaining == 0. {
                break;
            }
        }
        if remaining > 0. {
            if let Some(bg) = opaque.map(|h| h.shade(pass)).or(pass.backdrop) {
                rgb += bg.as_dvec3() * remaining;
                alpha = 1.;
            } else {
                rgb /= alpha;
            }
        }
        let first = &self.fragments[self.order[0]];
        Composite {
            hit: first.hit,
            depth: first.depth,
            rgb: rgb.as_vec3(),
            alpha: (alpha * 255.).round() as u8,
        }
    }
}

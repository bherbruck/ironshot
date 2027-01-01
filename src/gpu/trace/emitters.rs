//! Mesh light distribution shared by desktop and WebGPU. Each RG32Uint
//! texel pairs an integer CDF endpoint with a post-BVH triangle index.
use super::{
    GpuError,
    importance::{TICKETS, cdf},
};
use crate::{Instance, Scene};
use glam::{Vec2, Vec3};
use wgpu::{Device, Queue, TextureView, util::DeviceExt};

pub(super) struct Table {
    pub view: TextureView,
    pub count: u32,
}

pub(super) struct Builder {
    weights: Vec<f64>,
    side: usize,
}

pub(super) struct Cells {
    pub first: usize,
    pub side: usize,
}

fn luminance(c: Vec3) -> f64 {
    c.as_dvec3().dot(glam::DVec3::new(0.2126, 0.7152, 0.0722))
}

// Area-preserving square-to-triangle warp, also used in emitters.wgsl.
fn barycentric(p: Vec2) -> Vec2 {
    p - Vec2::splat(0.5 * p.min_element())
}

impl Builder {
    pub fn new(scene: &Scene) -> Self {
        let mapped: usize = scene
            .instances
            .iter()
            .filter(|inst| {
                inst.visible
                    && inst.material.emission.max_element() > 0.
                    && inst.mesh.uvs().is_some()
                    && inst
                        .textures
                        .as_ref()
                        .is_some_and(|maps| maps.emission.is_some())
            })
            .map(|i| i.mesh.indices().len())
            .sum();
        // Bound additional texels for maps to 2 MiB. Dense meshes revert
        // to one estimate per triangle, preserving the actual shader lookup.
        let side = (262_144 / mapped.max(1)).isqrt().clamp(1, 32);
        Self {
            weights: Vec::new(),
            side,
        }
    }

    pub fn push(
        &mut self,
        inst: &Instance,
        indices: [u32; 3],
        area: f32,
    ) -> Result<Cells, GpuError> {
        let base = inst.material.emission;
        let power = luminance(base);
        let first = self.weights.len();
        let map = inst.textures.as_ref().and_then(|set| set.emission.as_ref());
        let mapped = map.zip(inst.mesh.uvs());
        let side = if mapped.is_some() { self.side } else { 1 };
        if first + side * side > TICKETS {
            return Err(GpuError::Limit("mesh light distribution"));
        }
        if let Some((map, uvs)) = mapped {
            let [a, b, c] = indices.map(|i| uvs[i as usize]);
            let cell_area = f64::from(area) / (side * side) as f64;
            for y in 0..side {
                for x in 0..side {
                    let p = (Vec2::new(x as f32, y as f32) + Vec2::splat(0.5)) / side as f32;
                    let w = barycentric(p);
                    let uv = a * (1. - w.x - w.y) + b * w.x + c * w.y;
                    // A dark center may still have a bright subpixel.
                    let estimate = luminance(base * map.sample_color(uv)).max(0.001 * power);
                    self.weights.push(cell_area * estimate);
                }
            }
        } else {
            self.weights.push(f64::from(area) * power);
        }
        Ok(Cells { first, side })
    }

    pub fn upload(
        self,
        device: &Device,
        queue: &Queue,
        triangles: impl Iterator<Item = Cells>,
    ) -> Result<Table, GpuError> {
        let count = self.weights.len() as u32;
        let limit = device.limits().max_texture_dimension_2d;
        let width = count.clamp(1, limit);
        let height = count.max(1).div_ceil(width);
        if height > limit {
            return Err(GpuError::Limit("mesh light texture"));
        }
        let mut endpoints = vec![0; count as usize];
        cdf(&self.weights, &mut endpoints);
        drop(self.weights);
        let mut data = vec![[0u32; 2]; (width * height) as usize];
        if count > 0 {
            for (index, Cells { first, side }) in triangles.enumerate() {
                for cell in first..first + side * side {
                    data[cell] = [endpoints[cell], index as u32];
                }
            }
        }
        let texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("Mesh light CDF and triangle indices"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rg32Uint,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&data),
        );
        Ok(Table {
            view: texture.create_view(&Default::default()),
            count,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Material, Mesh,
        texture::{Filter, Texture, TextureMap, TextureSet},
    };

    #[test]
    fn textured_cells_favor_bright_regions_but_keep_full_support() {
        let mesh = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]])
            .unwrap()
            .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::ONE])
            .unwrap();
        let mut map = TextureMap::new(
            Texture::from_rgba8(2, 1, vec![0, 0, 0, 255, 255, 255, 255, 255]).unwrap(),
        );
        map.filter = Filter::Nearest;
        let lamp = Instance::new(
            mesh,
            Material {
                emission: Vec3::ONE,
                ..Material::default()
            },
        )
        .with_textures(TextureSet {
            emission: Some(map),
            ..TextureSet::default()
        });
        let mut scene = Scene::default();
        scene.push(lamp);
        let mut builder = Builder::new(&scene);
        let Cells { first, side } = builder.push(&scene.instances[0], [0, 1, 2], 0.5).unwrap();
        assert_eq!(first, 0);
        assert_eq!(side, 32);
        let mut endpoints = vec![0; side * side];
        cdf(&builder.weights, &mut endpoints);
        let mut lower = 0;
        let mut dark = 0;
        for (i, top) in endpoints.into_iter().enumerate() {
            assert!(top > lower);
            if i % side < side / 2 && i / side < side / 2 {
                dark += top - lower;
            }
            lower = top;
        }
        assert_eq!(lower, TICKETS as u32);
        assert!(dark > 0 && dark < lower / 1000);
    }
}
